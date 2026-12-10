#!/usr/bin/env node
// Runs every end-to-end series the figures use, one after the other, with one button on the device.
//
//   node scripts/suite.js --external --device iphone17pro-safari --public-host HOST   a phone
//   node scripts/suite.js                                                             this machine's Chrome
//
//   [--heights 20,22,24,26,28]  tree heights, through the Oblivious HTTP relay at each
//   [--direct-at 28]            heights that also get a direct series (the direct-vs-relay figure);
//                               default the largest height, "none" for none
//   [--series 20:relay,28:direct]   instead of the two above: exactly these series, in this order
//   [--profile constrained] [--runs 10] [--pause-ms 5000] [--cooldown-s 30] [--suite-port 3399]
//   [--no-proofs]               leave out the proving series (first by default: the Vega proofs alone,
//                               2^20 to 2^28, scripts/proofs.js -> results/<device>_vega_prove_results.json,
//                               then the Noir proofs of the appendix -> results/<device>_noir_prove_results.json)
//   [--skip-existing]           leave out the series that already have a results file
//   [--from 26]                 start further down the list: at this height's first series, at one
//                               series (--from 28:direct), or at "proofs" or "noir"; the series before it are
//                               left out, whether or not they have results
//   [--no-caddy]                --external: do not start Caddy (the HTTPS front); run it yourself
//   and bench.js's other options (--authenticator, --prover-threads, …), passed on to every series.
//
// Every series is a scripts/bench.js run of its own (its own deployment at that height, written to
// results/<device>/h<height>-<profile>-<transport>.json); this script runs them in turn, after the
// proving series (scripts/proofs.js), which times the proofs alone at every height.
//
// --external (a phone): this also starts Caddy for HTTPS and serves a small page at
// https://suite.HOST (Caddy routes it; the Caddyfile is written before the first series) that waits for each series and opens it. On the
// phone: open that address once and press Start. The page then runs every series by itself: the
// bench page sends its results to the server and comes back to the suite page, which opens the next
// series once that deployment is up. A few seconds' pause between runs (--pause-ms) and a cooldown
// between series (--cooldown-s) keep the phone from heat throttling.
const http = require('http');
const fs = require('fs');
const path = require('path');
const { spawn } = require('child_process');
const { option, writeCaddyfile } = require('./run-local');

const argv = process.argv.slice(2);
const flag = (name) => argv.includes(`--${name}`);
if (flag('help')) {
  const lines = fs.readFileSync(__filename, 'utf8').split('\n').slice(1);
  console.log(lines.slice(0, lines.findIndex((l) => !l.startsWith('//'))).map((l) => l.replace(/^\/\/ ?/, '')).join('\n'));
  process.exit(0);
}

const external = flag('external');
const device = option(argv, 'device', external ? null : 'laptop-chrome');
if (!device) throw new Error('--external needs --device NAME (e.g. iphone17pro-safari)');
const publicHost = option(argv, 'public-host', null);
const profile = option(argv, 'profile', 'constrained');
const suitePort = Number(option(argv, 'suite-port', 3399));
const cooldownMs = Number(option(argv, 'cooldown-s', 30)) * 1000;

function seriesList() {
  const given = option(argv, 'series', null);
  if (given) {
    return given.split(',').map((s) => {
      const [h, transport = 'relay'] = s.split(':');
      if (!['direct', 'relay'].includes(transport)) throw new Error(`--series: ${s}: transport is direct or relay`);
      return { height: Number(h), transport };
    });
  }
  const heights = option(argv, 'heights', '20,22,24,26,28').split(',').map(Number);
  const directArg = option(argv, 'direct-at', String(Math.max(...heights)));
  const direct = directArg === 'none' ? [] : directArg.split(',').map(Number);
  // At each height relay first, then direct: the same deployment height back to back.
  return heights.flatMap((height) => [{ height, transport: 'relay' }, ...(direct.includes(height) ? [{ height, transport: 'direct' }] : [])]);
}

// A proving series: s.proofs is the prover, 'vega' or 'noir'.
const resultPath = (s) => (s.proofs
  ? path.join(__dirname, '..', '..', 'results', `${device}_${s.proofs}_prove_results.json`)
  : path.join(__dirname, '..', 'results', device, `h${s.height}-${profile}-${s.transport}.json`));
const label = (s) => (s.proofs ? `${s.proofs === 'noir' ? 'Noir' : 'Vega'} proofs alone, 2^20 to 2^28` : `2^${s.height}, ${s.transport === 'relay' ? 'Oblivious HTTP' : 'direct'}`);
let series = [...(flag('no-proofs') || option(argv, 'series', null) ? [] : [{ proofs: 'vega' }, { proofs: 'noir' }]), ...seriesList()];
const from = option(argv, 'from', null);
if (from) {
  const [h, transport] = from.split(':');
  const at = series.findIndex((s) => (from === 'proofs' ? s.proofs : from === 'noir' ? s.proofs === 'noir'
    : !s.proofs && s.height === Number(h) && (!transport || s.transport === transport)));
  if (at < 0) throw new Error(`--from ${from}: no such series (the list: ${series.map(label).join('; ')})`);
  series = series.slice(at);
}
if (flag('skip-existing')) series = series.filter((s) => !fs.existsSync(resultPath(s)));

// The options bench.js gets for every series: everything but this script's own.
const own = new Set(['heights', 'direct-at', 'series', 'from', 'cooldown-s', 'suite-port', 'skip-existing', 'no-caddy', 'no-proofs', 'profile', 'height', 'transport', 'out']);
const passOn = [];
for (let i = 0; i < argv.length; i++) {
  const name = argv[i].startsWith('--') ? argv[i].slice(2) : null;
  const takesValue = i + 1 < argv.length && !argv[i + 1].startsWith('--');
  if (name && own.has(name)) { if (takesValue) i++; continue; }
  passOn.push(argv[i]);
}
if (!passOn.includes('--pause-ms')) passOn.push('--pause-ms', '5000');

// --- The suite page (external only) ---

const suiteRun = Date.now().toString(36);
const state = { series: series.map((s) => ({ ...s, status: 'waiting' })), job: null, next: null, finished: false, jobs: 0 };

const PAGE = `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Pirsona benchmark suite</title>
<style>
  body { font: 16px/1.45 -apple-system, system-ui, sans-serif; margin: 1.2rem; max-width: 40rem; color: #222; }
  button { font: inherit; font-size: 1.2rem; padding: .8rem 1.6rem; border-radius: .6rem; border: 0; background: #1f6feb; color: #fff; }
  button:disabled { background: #999; }
  table { border-collapse: collapse; margin: 1rem 0; width: 100%; }
  td { padding: .3rem .4rem; border-bottom: 1px solid #ddd; }
  .running { font-weight: 600; } .failed { color: #b00; } .done { color: #186a2e; }
  #note { color: #555; font-size: .9rem; }
</style></head><body>
<h1>Pirsona benchmark suite</h1>
<p>Press Start once. The page then runs every series below by itself, opening the benchmark page for
each and coming back here between series. Keep Safari in front and the phone on power; set
Auto-Lock to Never if the screen still turns off.</p>
<button id="start">Start</button>
<p id="status"></p>
<table id="series"></table>
<p id="note">Device: ${device}. Link: ${profile}. Results are written on the server as each series ends.</p>
<script>
const after = new URLSearchParams(location.search).get('after');
const armed = () => localStorage.getItem('pirsona-suite') === 'armed';
let lock = null;
async function keepAwake() { try { lock = await navigator.wakeLock?.request('screen'); } catch (_) {} }
document.getElementById('start').onclick = () => { localStorage.setItem('pirsona-suite', 'armed'); keepAwake(); poll(); };
async function poll() {
  let s;
  try { s = await (await fetch('/state', { cache: 'no-store' })).json(); }
  catch (_) { document.getElementById('status').textContent = 'The suite runner is not reachable; retrying…'; return; }
  document.getElementById('series').innerHTML = s.series.map((x) =>
    '<tr class="' + x.status + '"><td>' + (x.proofs ? (x.proofs === 'noir' ? 'Noir' : 'Vega') + ' proofs alone, 2<sup>20</sup> to 2<sup>28</sup>' : '2<sup>' + x.height + '</sup>, ' + (x.transport === 'relay' ? 'Oblivious HTTP' : 'direct'))
    + '</td><td>' + x.status + (x.summary ? ' (' + x.summary + ')' : '') + '</td></tr>').join('');
  const btn = document.getElementById('start');
  btn.disabled = armed() || s.finished;
  btn.textContent = s.finished ? 'Finished' : armed() ? 'Running…' : 'Start';
  const status = document.getElementById('status');
  if (s.finished) { status.textContent = 'All series done. You can close this page.'; localStorage.removeItem('pirsona-suite'); return; }
  if (s.job && String(s.job.id) !== after) {
    if (armed()) { status.textContent = 'Opening ' + s.job.label + '…'; location.href = s.job.url; return; }
    status.textContent = 'Ready: press Start.';
  } else {
    status.textContent = s.next ? 'Next: ' + s.next + '. ' + (s.wait || '') : 'Waiting for the server…';
  }
}
poll(); setInterval(poll, 2000);
if (armed()) keepAwake();
</script></body></html>`;

function serveSuite() {
  const server = http.createServer((req, res) => {
    const url = new URL(req.url, 'http://x');
    if (req.method === 'GET' && url.pathname === '/') {
      res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8', 'Cache-Control': 'no-store' }).end(PAGE);
    } else if (req.method === 'GET' && url.pathname === '/state') {
      res.writeHead(200, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' }).end(JSON.stringify(state));
    } else if (req.method === 'POST' && url.pathname === '/job' && ['127.0.0.1', '::1', '::ffff:127.0.0.1'].includes(req.socket.remoteAddress)) {
      // From bench.js on this machine: the address of the series it just started.
      let body = '';
      req.on('data', (c) => { body += c; });
      req.on('end', () => {
        const { url: jobUrl, label } = JSON.parse(body);
        const id = ++state.jobs;
        // suiteRun: what a page saved for a series of an earlier start of the suite is not taken up.
        state.job = { id, label, url: `${jobUrl}&suiteJob=${id}&suiteRun=${suiteRun}` };
        state.wait = null;
        res.writeHead(204).end();
      });
    } else {
      res.writeHead(404).end();
    }
  });
  return new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(suitePort, '127.0.0.1', () => resolve(server));
  });
}

function runSeries(s) {
  const suiteArgs = external ? ['--suite-port', String(suitePort)] : [];
  const threads = option(argv, 'prover-threads', null);
  const args = s.proofs
    ? [path.join(__dirname, 'proofs.js'), ...passOn, '--prover', s.proofs, ...(threads ? ['--threads', threads] : []), '--device', device, ...suiteArgs]
    : [path.join(__dirname, 'bench.js'), ...passOn, '--height', String(s.height), '--transport', s.transport, '--profile', profile, '--device', device, ...suiteArgs];
  return new Promise((resolve) => {
    const child = spawn(process.execPath, args, { stdio: ['ignore', 'pipe', 'inherit'] });
    let out = '';
    child.stdout.on('data', (c) => { out += c; });
    current = child;
    child.on('exit', (code) => {
      current = null;
      let summary = null;
      try { summary = JSON.parse(out); } catch (_) { /* failed before a result */ }
      resolve({ code, summary });
    });
  });
}

let current = null;
let caddy = null;
for (const signal of ['SIGINT', 'SIGTERM']) {
  process.once(signal, () => { if (current) current.kill('SIGTERM'); if (caddy) caddy.kill('SIGTERM'); setTimeout(() => process.exit(130), 500); });
}

// The HTTPS front (ports 80 and 443, certificates from Let's Encrypt), for as long as the suite
// runs. --no-caddy leaves it to you: caddy run --config Caddyfile.local, in e2e/.
function startCaddy() {
  const manual = 'in e2e/, in a second terminal: caddy run --config Caddyfile.local   (ports 80 and 443 open)';
  if (flag('no-caddy')) { console.error(`\nHTTPS: ${manual}`); return; }
  caddy = spawn('caddy', ['run', '--config', 'Caddyfile.local', '--adapter', 'caddyfile'], { cwd: path.join(__dirname, '..'), stdio: ['ignore', 'ignore', 'pipe'] });
  let tail = '';
  caddy.stderr.on('data', (c) => { tail = (tail + c).slice(-2000); });
  caddy.on('error', () => { caddy = null; console.error(`\nCaddy is not installed (https://caddyserver.com/docs/install). Install it and start again, or ${manual}`); });
  caddy.on('exit', (code) => {
    if (caddy && code) console.error(`\nCaddy stopped (code ${code}); its last output:\n${tail}\nFix it and start again, or ${manual}`);
    caddy = null;
  });
  caddy.on('spawn', () => console.error('HTTPS: started Caddy (ports 80 and 443 must be open to the internet).'));
}

async function main() {
  if (!series.length) { console.error('Nothing to run (every series has a results file; drop --skip-existing to rerun).'); return; }
  console.error(`${series.length} series on ${device}: ${series.map(label).join('; ')}`);
  let server = null;
  if (external) {
    server = await serveSuite();
    if (publicHost) {
      const port = Number(option(argv, 'port', 3400));
      writeCaddyfile({ publicHost, port, pirPort: Number(option(argv, 'pir-port', 8480)), relayPort: Number(option(argv, 'relay-port', 3401)),
        relayUrl: option(argv, 'relay-url', null), suitePort });
      startCaddy();
    }
    const page = publicHost ? `https://suite.${publicHost}` : `http://localhost:${suitePort}`;
    console.error(`\nOn the device, open ${page} and press Start.\n`);
  }
  const failed = [];
  for (const [i, s] of series.entries()) {
    const entry = state.series[i];
    entry.status = 'running';
    state.next = label(s);
    state.wait = s.proofs ? 'Starting the server…' : 'Starting the server at this height (2^26 and 2^28 take a few minutes)…';
    console.error(`\n== Series ${i + 1} of ${series.length}: ${label(s)} ==`);
    const { code, summary } = await runSeries(s);
    state.job = null;
    entry.status = code === 0 ? 'done' : 'failed';
    if (summary?.proofs) entry.summary = summary.proofs.map((p) => `2^${p.height}: ${Math.round(p.signatureMs + p.accumulatorMs)} ms`).join(', ');
    else if (summary) entry.summary = `${summary.verified} of ${summary.runs} verified, median ${(summary.medianMs.tapToVerified / 1000).toFixed(1)} s`;
    if (code !== 0) failed.push(label(s));
    if (i + 1 < series.length && cooldownMs) {
      state.next = label(series[i + 1]);
      state.wait = `Cooling down for ${cooldownMs / 1000} s…`;
      console.error(`Cooling down for ${cooldownMs / 1000} s…`);
      await new Promise((r) => setTimeout(r, cooldownMs));
    }
  }
  state.finished = true;
  state.next = null;
  if (caddy) setTimeout(() => caddy && caddy.kill('SIGTERM'), 60000).unref();
  console.error(`\nSuite done: ${series.length - failed.length} of ${series.length} series complete${failed.length ? `; failed: ${failed.join(', ')}` : ''}.`);
  console.error('Then, in the repository root: make compare   (the figures from your results next to the paper\'s)');
  if (server) setTimeout(() => server.close(), 10_000); // let the page see "finished"
  if (failed.length) process.exitCode = 1;
}

main().catch((e) => {
  console.error(e.message);
  process.exitCode = 1;
});
