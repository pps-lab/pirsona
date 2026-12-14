#!/usr/bin/env node
// Runs the end-to-end benchmark page (/bench/e2e) in headless Chrome and saves its results.
//
//   node scripts/bench.js [--runs 10] [--transport direct|relay] [--profile NAME]
//                         [--up MBIT --down MBIT --rtt MS]      a link of your own
//                         [--prompt-ms 0] [--think-ms 0] [--warm]
//                         [--height 20] [--no-fill] [--prover-threads 8]
//                         [--device laptop-chrome] [--external] [--public-host HOST]
//                         [--authenticator mock|platform|cross-platform]
//                         [--out results/<device>/h<height>-<profile>-<transport>.json]
//                         [--url https://host]   a deployment that is already running, e.g. on the
//                                                server of make server REMOTE=...; its link is shaped
//                                                there, --profile only names the results
//                         [--relay-url URL]          an external relay (see run-local.js)
//                         [--relay-rtt 20]           round trip (ms) between the local relay and the gateway
//                                                    (no throughput cap; 0: none; with --url, the deployment's)
//                         [--port 3400] [--pir-port 8480] [--relay-port 3401]   of the local deployment
//                         [--pause-ms 500]           between runs
//                         [--chrome PATH] [--headful] [--verbose]
//
// The link is a shaping proxy between the browser and the services (scripts/link-shaper.js): one
// uplink and one downlink with a throughput cap each, and a round-trip time.
//
// --transport relay sends every request of the widget through the Oblivious HTTP relay
// (?pirsona_ohttp=1 on the bench page); direct calls the server and the PIR service themselves.
// Without --url this starts the local deployment (scripts/run-local.js) and stops it afterwards.
//
// Every run is a first visit: it runs in a new browser context (empty HTTP cache, no open
// connections), the same way for both transports. --warm runs them all in one tab instead, so only
// the first downloads the widget, the prover and the PIR client. (--external: the page bypasses the
// cache for the prover and PIR wasm itself, as it cannot clear the device's cache.)
//
// --height runs the whole deployment at that tree height (PIR service, app server, prover).
// --external drives no browser: it prints the bench page's address, to open on another device
// (a phone; with --public-host for HTTPS, see README.md), and waits for the page to send its results.
// --device names the device in the results path; record what it is (model, browser) with --device.
// --prover-threads: default 8 here and 4 with --external, the paper's laptop and phone settings
// (as scripts/proofs.js).
const fs = require('fs');
const path = require('path');
const { start, option, RELAY_RTT_MS } = require('./run-local');
const { PROFILES, linkFromArgs, describe } = require('./link-shaper');
const { launchChrome, environment } = require('./chrome');

const argv = process.argv.slice(2);
const flag = (name) => argv.includes(`--${name}`);
if (flag('help')) {
  const lines = fs.readFileSync(__filename, 'utf8').split('\n').slice(1);
  console.log(lines.slice(0, lines.findIndex((l) => !l.startsWith('//'))).map((l) => l.replace(/^\/\/ ?/, '')).join('\n'));
  console.log(`\nProfiles: ${Object.entries(PROFILES).map(([k, v]) => (v ? `${k} (${describe(v)})` : k)).join('; ')}`);
  process.exit(0);
}

const transport = option(argv, 'transport', 'direct');
if (!['direct', 'relay'].includes(transport)) throw new Error('--transport is direct or relay');
const { name: profileName, link } = linkFromArgs(argv);
const runs = Number(option(argv, 'runs', 10));
const height = Number(option(argv, 'height', 20));
const device = option(argv, 'device', flag('external') ? null : 'laptop-chrome');
if (!device) throw new Error('--external needs --device NAME (e.g. iphone17pro-safari)');
const proverThreads = Number(option(argv, 'prover-threads', flag('external') ? 4 : 8));
const relayRtt = Number(option(argv, 'relay-rtt', RELAY_RTT_MS));
// --suite-port PORT: scripts/suite.js runs this, its page on the device waits at that port for the
// next series: hand it this series' address instead of only printing it.
const suitePort = option(argv, 'suite-port', null);
const out = path.resolve(option(argv, 'out', path.join(__dirname, '..', 'results', device, `h${height}-${profileName}-${transport}.json`)));

// Where the bench page keeps its software passkey (widget/src/auth/mock-passkey.ts).
const MOCK_KEY = 'pirsona:mock-passkey';

const median = (a) => {
  const s = a.filter((x) => typeof x === 'number').sort((x, y) => x - y);
  if (!s.length) return null;
  return Math.round((s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2) * 10) / 10;
};

// Every request of a run as { path, ms, up, down }. Relayed runs list their calls themselves; a direct
// run's are read from the widget's metric rows.
const DIRECT_EVENTS = { pir_params: '/v1/pir/params', pir_lookup: '/v1/pir/lookup', pir_path: '/v1/pir/path' };
// The handler's own time from a Server-Timing header: `total`, else the sum of the entries.
function serverMsOf(header) {
  if (!header) return null;
  const entries = String(header).split(',').map((part) => ({ name: part.trim().split(';')[0], dur: Number(/dur=([\d.]+)/.exec(part)?.[1]) })).filter((e) => Number.isFinite(e.dur));
  if (!entries.length) return null;
  return entries.find((e) => e.name === 'total')?.dur ?? entries.reduce((s, e) => s + e.dur, 0);
}
function requestsOf(run) {
  const listed = run.requests.map((q) => ({ path: q.path.replace(/\/widget\/[0-9a-f]{32}\//, '/widget/:id/'), ms: q.totalMs, up: q.bytesUp || 0, down: q.bytesDown || 0, serverMs: q.serverMs ?? null }));
  if (listed.length > 1) return listed;
  const fromRows = (run.events || [])
    .filter((e) => e.event in DIRECT_EVENTS || e.event === 'http' || e.event === 'proof_submit')
    .map((e) => ({ path: DIRECT_EVENTS[e.event] || e.meta?.path || e.event, ms: e.duration, up: e.bytesUp || 0, down: e.bytesDown || 0, serverMs: serverMsOf(e.meta?.serverTiming) }));
  return [...listed, ...fromRows];
}

function summarize(result) {
  const ok = result.runs.filter((r) => r.ok);
  const stages = {};
  for (const key of new Set(ok.flatMap((r) => Object.keys(r.stages || {})))) stages[key] = median(ok.map((r) => r.stages[key]));
  const perRun = ok.map(requestsOf);
  const sum = (list, field) => list.reduce((s, q) => s + q[field], 0);
  const requests = {};
  for (const p of new Set(perRun.flat().map((q) => q.path))) {
    const of = (field) => median(perRun.map((list) => sum(list.filter((q) => q.path === p), field)));
    const server = perRun.map((list) => list.filter((q) => q.path === p && q.serverMs != null)).filter((l) => l.length).map((l) => sum(l, 'serverMs'));
    requests[p] = { perRun: median(perRun.map((list) => list.filter((q) => q.path === p).length)), ms: of('ms'), bytesUp: of('up'), bytesDown: of('down'), serverMs: median(server) };
  }
  return {
    runs: result.runs.length,
    verified: ok.length,
    keyVia: [...new Set(ok.map((r) => r.keyVia))],
    medianMs: { total: median(ok.map((r) => r.totalMs)), tapToVerified: median(ok.map((r) => r.tapToVerifiedMs)), ...stages },
    // Per run: what the requests carried (inside the encryption, for relayed ones), and what the
    // widget's page downloaded (scripts, styles, the prover and PIR wasm).
    medianBytes: {
      requestsUp: median(perRun.map((list) => sum(list, 'up'))),
      requestsDown: median(perRun.map((list) => sum(list, 'down'))),
      pageDownloads: median(ok.map((r) => r.resources.reduce((s, d) => s + (d.transfer || 0), 0))),
    },
    requests,
  };
}

// Where and with what the measurement was taken, stored with the results.
const cleanup = [];

async function main() {
  let deployment = null;
  let chrome = null;
  let profileDir = null;
  try {
    const given = option(argv, 'url', null);
    if (!given) {
      console.error('Starting the local deployment…');
      deployment = await start({
        quiet: !flag('verbose'), relayUrl: option(argv, 'relay-url', null), relayRtt, link,
        port: Number(option(argv, 'port', 3400)), pirPort: Number(option(argv, 'pir-port', 8480)), relayPort: Number(option(argv, 'relay-port', 3401)),
        height, fill: !flag('no-fill'), publicHost: option(argv, 'public-host', null),
        suitePort: suitePort ? Number(suitePort) : null,
      });
    }
    if (deployment) cleanup.push(deployment.stop);
    const base = given || deployment.url;
    const query = new URLSearchParams({
      autostart: '1', runs: String(runs), pauseMs: option(argv, 'pause-ms', '500'),
      promptMs: option(argv, 'prompt-ms', '0'), thinkMs: option(argv, 'think-ms', '0'),
      coldCache: flag('warm') ? '0' : '1',
      pirsona_ohttp: transport === 'relay' ? '1' : '0',
      proverThreads: String(proverThreads),
      // mock (default): the page's software key; platform / cross-platform: a real passkey or
      // security key, registered on the page first, confirmed by hand in every run (--external).
      authenticator: option(argv, 'authenticator', 'mock'),
    });
    if (given && link) console.error(`Note: --url is given, so the link is not shaped here: the deployment at ${given} must shape it (run-local.js --profile ${profileName}).`);
    console.error(`${runs} runs, ${transport}, height ${height}, link: ${describe(link)}`
      + (transport === 'relay' && !option(argv, 'relay-url', null) ? `, relay to gateway: ${relayRtt} ms round trip` : ''));

    let result;
    let browserName = null;
    if (flag('external')) {
      // Another device runs the page and posts its result to the server (bench-e2e.ts, ?report=1).
      // The app server itself, not through the link: only the page's own traffic is shaped.
      const poll = deployment ? `http://127.0.0.1:${deployment.appPort}` : base;
      const since = Date.now();
      query.set('report', '1');
      if (deployment?.publicHost && !suitePort) console.error('HTTPS: in e2e/, run "caddy run --config Caddyfile.local" now (ports 80 and 443 open).');
      if (suitePort) {
        const publicHost = deployment?.publicHost;
        query.set('suite', publicHost ? `https://suite.${publicHost}` : `http://localhost:${suitePort}`);
        await fetch(`http://127.0.0.1:${suitePort}/job`, {
          method: 'POST', headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ url: `${base}/bench/e2e?${query}`, label: `2^${height}, ${transport}` }),
        });
        console.error('Handed to the suite page on the device; waiting for its results…');
      } else {
        console.error(`\nOpen on the device:\n\n  ${base}/bench/e2e?${query}\n\nWaiting for its results…`);
      }
      for (;;) {
        await new Promise((r) => setTimeout(r, 2000));
        const res = await fetch(`${poll}/bench/results?since=${since}`).catch(() => null);
        if (res && res.status === 200) {
          result = (await res.json()).result;
          break;
        }
      }
      browserName = result.config?.userAgent || null;
    } else {
      ({ result, browserName } = await runInChrome(base, query));
    }

    // How many leaves the PIR service filled with generated credentials (0 with --no-fill: only the
    // registered ones), as the deployment reports it.
    const pir = await fetch(`${base}/v1/pir`).then((r) => r.json()).catch(() => null);
    const output = {
      device, height, filledLeaves: pir?.sync ? (pir.sync.fill || 0) : null, profile: profileName, link, transport, relayUrl: transport === 'relay' ? (deployment?.relayUrl || null) : null,
      // The hop between the relay and the gateway (round trip in ms, no throughput cap); null for
      // direct series, an external relay, or --relay-rtt 0. With --url it is the deployment's, as --relay-rtt names it.
      relayHop: transport === 'relay' && !option(argv, 'relay-url', null) && relayRtt > 0 ? { rtt: relayRtt } : null,
      // Where the system ran: this machine, or the deployment given with --url (make server REMOTE=...).
      deployment: given ? { url: given, linkShapedThere: Boolean(link) } : { url: 'local' },
      // The host this ran on; for --external the page's own device is in config (userAgent, cores).
      environment: environment(browserName),
      summary: summarize(result),
      ...result,
    };
    fs.mkdirSync(path.dirname(out), { recursive: true });
    fs.writeFileSync(out, JSON.stringify(output, null, 2) + '\n');
    console.log(JSON.stringify(output.summary, null, 2));
    console.error(`Wrote ${path.relative(process.cwd(), out)}`);
    for (const r of result.runs.filter((x) => !x.ok)) console.error(`Run ${r.n} failed: ${r.error || 'no result'}`);
    if (output.summary.verified !== result.runs.length) process.exitCode = 1;
  } finally {
    if (chrome) chrome.kill();
    if (deployment) deployment.stop();
    if (profileDir) setTimeout(() => fs.rmSync(profileDir, { recursive: true, force: true }), 500);
  }

  async function runInChrome(base, query) {
    let cdp;
    ({ chrome, profileDir, cdp } = await launchChrome({ chromePath: option(argv, 'chrome', null), headful: flag('headful') }));
    cleanup.push(() => chrome.kill());
    const browser = await cdp.send('Browser.getVersion').catch(() => ({}));

    // Results and errors per page (CDP session).
    const waiting = new Map();
    cdp.on((msg) => {
      const finish = waiting.get(msg.sessionId);
      if (msg.method === 'Runtime.consoleAPICalled') {
        const text = msg.params.args.map((a) => a.value).join(' ');
        if (process.env.BENCH_DEBUG) console.error(`console: ${text.slice(0, 300)}`);
        if (finish && text.startsWith('[bench-e2e] ')) finish.resolve(JSON.parse(text.slice('[bench-e2e] '.length)));
      } else if (msg.method === 'Runtime.exceptionThrown') {
        console.error('Page error:', msg.params.exceptionDetails.exception?.description || msg.params.exceptionDetails.text);
      }
    });

    // Opens the bench page with `q` in a new tab (of `browserContextId`, if given), waits for its
    // result and closes the tab. `before` runs on the tab before it navigates.
    async function runPage(q, { browserContextId, before, timeoutMs, quietStatus } = {}) {
      const { targetId } = await cdp.send('Target.createTarget', { url: 'about:blank', ...(browserContextId ? { browserContextId } : {}) });
      const { sessionId: page } = await cdp.send('Target.attachToTarget', { targetId, flatten: true });
      let finish;
      const done = new Promise((resolve, reject) => { finish = { resolve, reject }; });
      waiting.set(page, finish);
      await cdp.send('Runtime.enable', {}, page);
      await cdp.send('Page.enable', {}, page);
      if (before) await before(page);
      await cdp.send('Page.navigate', { url: `${base}/bench/e2e?${q}` }, page);

      // The page stops on its first error without logging a result: watch its status line too.
      let lastStatus = '';
      const poll = setInterval(async () => {
        try {
          const { result } = await cdp.send('Runtime.evaluate', {
            expression: "(() => { const e = document.querySelector('#progress'); return e ? JSON.stringify({ text: e.textContent, err: e.classList.contains('err') }) : null; })()",
            returnByValue: true,
          }, page);
          const status = result.value && JSON.parse(result.value);
          if (status?.text && status.text !== lastStatus) {
            lastStatus = status.text;
            if (!quietStatus) console.error(status.text);
          }
          if (status?.err) finish.reject(new Error(status.text));
        } catch (_) { /* navigating */ }
      }, 1000);
      const timeout = setTimeout(() => finish.reject(new Error('Timed out')), timeoutMs);
      try {
        const result = await done;
        // The mock passkey this page registered or used, for the next fresh context.
        const { result: key } = await cdp.send('Runtime.evaluate', { expression: `localStorage.getItem(${JSON.stringify(MOCK_KEY)})`, returnByValue: true }, page).catch(() => ({ result: {} }));
        return { result, mockKey: key?.value || null };
      } finally {
        clearInterval(poll);
        clearTimeout(timeout);
        waiting.delete(page);
        await cdp.send('Target.closeTarget', { targetId }).catch(() => {});
      }
    }

    let result;
    if (flag('warm')) {
      // One tab runs every check: the first downloads everything, the rest find it in the cache.
      ({ result } = await runPage(query, { timeoutMs: runs * 200_000 + 120_000 }));
    } else {
      // A first visit per check: every run in a new browser context, i.e. an empty HTTP cache (and
      // compiled-code cache) and no open connections, the same for both transports. The page runs
      // one check there; the mock passkey of the first context is copied into the next ones.
      let mockKey = null;
      const runsDone = [];
      let config = null;
      for (let n = 1; n <= runs; n++) {
        console.error(`Run ${n} of ${runs} (fresh browser context)…`);
        const { browserContextId } = await cdp.send('Target.createBrowserContext', { disposeOnDetach: true });
        try {
          const q = new URLSearchParams(query);
          q.set('runs', '1');
          q.set('coldCache', '0'); // nothing is cached in a new context: no need to bypass the cache
          const before = mockKey && ((page) => cdp.send('Page.addScriptToEvaluateOnNewDocument', {
            source: `try { if (!localStorage.getItem(${JSON.stringify(MOCK_KEY)})) localStorage.setItem(${JSON.stringify(MOCK_KEY)}, ${JSON.stringify(mockKey)}); } catch (_) {}`,
          }, page));
          const out = await runPage(q, { browserContextId, before, timeoutMs: 320_000, quietStatus: true });
          mockKey = mockKey || out.mockKey;
          config = config || out.result.config;
          for (const r of out.result.runs) runsDone.push({ ...r, n, coldCache: true });
          const last = runsDone[runsDone.length - 1];
          console.error(last?.ok ? `  verified, tap to verified ${Math.round(last.tapToVerifiedMs)} ms` : `  failed: ${last?.error || 'no result'}`);
        } finally {
          await cdp.send('Target.disposeBrowserContext', { browserContextId }).catch(() => {});
        }
        if (n < runs) await new Promise((r) => setTimeout(r, Number(query.get('pauseMs')) || 0));
      }
      result = { config: { ...config, runs, coldCache: true, firstVisit: 'a new browser context per run' }, runs: runsDone };
    }
    cdp.close();
    return { result, browserName: browser.product || null };
  }
}

for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => { for (const stop of cleanup) stop(); process.exit(130); });

main().catch((e) => {
  console.error(e.message);
  process.exitCode = 1;
});
