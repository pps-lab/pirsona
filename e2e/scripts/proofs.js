#!/usr/bin/env node
// Runs a proving benchmark page in headless Chrome, or on another device, and saves the proving
// times per tree height where the tables and figures read them: the Vega proofs (/bench/proofs),
// or with --prover noir the Noir proofs of the appendix (/bench/noir/, built by npm run build:noir).
//
//   node scripts/proofs.js [--prover vega|noir] [--heights 20,22,24,26,28] [--iterations 10] [--threads 8]
//                          [--device laptop-chrome] [--external] [--public-host HOST]
//                          [--out ../results/<device>_<prover>_prove_results.json]
//                          [--url http://host:port]   a deployment that is already running
//                          [--port 3400] [--pir-port 8480] [--relay-port 3401]   of the local deployment
//                          [--chrome PATH] [--headful] [--verbose]
//
// The page (widget/src/bench-proofs.ts) proves the split pair, the signature proof and the
// accumulator proof, with the widget's prover: per height one untimed pair, then --iterations
// timed pairs. The assertion comes from a software key and the Merkle path is synthetic, so no
// PIR or registration is involved; the deployment only serves the page and the prover.
//
// --threads: prover threads; default 8 here and 4 with --external, the paper's laptop (Apple M5
// Pro) and phone (iPhone 17 Pro) settings. --external drives no browser: it prints the page's
// address, to open on another device (with --public-host for HTTPS, see README.md), and waits
// for its results; scripts/suite.js runs it as the first series on a phone.
//
// The Noir page (noir/src/main.js) proves the same pair with the Noir circuits and barretenberg
// (UltraHonk), also with a software key; it verifies both proofs in the browser on a laptop, not
// on a phone (memory).
//
// The results file is read by scripts/plots/gen_plot_data.py (results/*prove_results*), as the
// device "<device>-vega", or "<device>" for the Noir proofs.
const fs = require('fs');
const path = require('path');
const { start, option } = require('./run-local');
const { launchChrome, environment } = require('./chrome');

const argv = process.argv.slice(2);
const flag = (name) => argv.includes(`--${name}`);
if (flag('help')) {
  const lines = fs.readFileSync(__filename, 'utf8').split('\n').slice(1);
  console.log(lines.slice(0, lines.findIndex((l) => !l.startsWith('//'))).map((l) => l.replace(/^\/\/ ?/, '')).join('\n'));
  process.exit(0);
}

const external = flag('external');
const prover = option(argv, 'prover', 'vega');
if (!['vega', 'noir'].includes(prover)) throw new Error('--prover is vega or noir');
const PAGE = prover === 'noir' ? '/bench/noir/' : '/bench/proofs';
const TAG = prover === 'noir' ? '[bench-noir] ' : '[bench-proofs] ';
if (prover === 'noir' && !fs.existsSync(path.join(__dirname, '..', 'noir', 'dist', 'index.html'))) {
  throw new Error('The Noir page is not built: run "npm run build:noir" in e2e/ first');
}
const device = option(argv, 'device', external ? null : 'laptop-chrome');
if (!device) throw new Error('--external needs --device NAME (e.g. iphone17pro-safari)');
const heights = option(argv, 'heights', '20,22,24,26,28');
const iterations = Number(option(argv, 'iterations', 10));
const threads = Number(option(argv, 'threads', external ? 4 : 8));
const suitePort = option(argv, 'suite-port', null);
const out = path.resolve(option(argv, 'out', path.join(__dirname, '..', '..', 'results', `${device}_${prover}_prove_results.json`)));

const cleanup = [];
for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => { for (const stop of cleanup) stop(); process.exit(130); });

async function main() {
  let deployment = null;
  const given = option(argv, 'url', null);
  try {
    if (!given) {
      console.error('Starting the local deployment…');
      deployment = await start({
        quiet: !flag('verbose'), height: 20, fill: false, // the proofs alone need no credential set
        port: Number(option(argv, 'port', 3400)), pirPort: Number(option(argv, 'pir-port', 8480)), relayPort: Number(option(argv, 'relay-port', 3401)),
        publicHost: option(argv, 'public-host', null), suitePort: suitePort ? Number(suitePort) : null,
      });
      cleanup.push(deployment.stop);
    }
    const base = given || deployment.url;
    const query = new URLSearchParams({ autostart: '1', heights, iterations: String(iterations), threads: String(threads), device });
    console.error(`${prover === 'noir' ? 'Noir' : 'Vega'} proofs on ${device}: heights ${heights}, ${iterations} per height, ${threads} threads`);

    let result;
    let browserName = null;
    if (external) {
      query.set('report', '1');
      const poll = deployment ? `http://127.0.0.1:${deployment.appPort}` : base;
      const since = Date.now();
      if (suitePort) {
        const publicHost = deployment?.publicHost;
        query.set('suite', publicHost ? `https://suite.${publicHost}` : `http://localhost:${suitePort}`);
        await fetch(`http://127.0.0.1:${suitePort}/job`, {
          method: 'POST', headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ url: `${base}${PAGE}?${query}`, label: `${prover} proofs` }),
        });
        console.error('Handed to the suite page on the device; waiting for its results…');
      } else {
        if (deployment?.publicHost) console.error('HTTPS: in e2e/, run "caddy run --config Caddyfile.local" now (ports 80 and 443 open).');
        console.error(`\nOpen on the device:\n\n  ${base}${PAGE}?${query}\n\nWaiting for its results…`);
      }
      for (;;) {
        await new Promise((r) => setTimeout(r, 2000));
        const res = await fetch(`${poll}/bench/results?since=${since}`).catch(() => null);
        if (res && res.status === 200) {
          result = (await res.json()).result;
          break;
        }
      }
      browserName = result.results?.[0]?.userAgent || null;
    } else {
      ({ result, browserName } = await runInChrome(`${base}${PAGE}?${query}`));
    }

    if (!result.results?.length) throw new Error(`No proofs measured${result.error ? `: ${result.error}` : ''}`);
    const env = environment(browserName);
    const records = result.results.map((r) => ({ ...r, device, environment: env }));
    fs.mkdirSync(path.dirname(out), { recursive: true });
    fs.writeFileSync(out, JSON.stringify(records, null, 2) + '\n');
    for (const r of records) {
      console.error(`2^${r.merklePathLength}: signature ${Math.round(r.signatureProofMs.median)} ms, accumulator ${Math.round(r.accumulatorProofMs.median)} ms (medians, ${r.threads} threads)`);
    }
    // For scripts/suite.js: the medians per height.
    console.log(JSON.stringify({ prover, proofs: records.map((r) => ({ height: r.merklePathLength, signatureMs: r.signatureProofMs.median, accumulatorMs: r.accumulatorProofMs.median })) }));
    console.error(`Wrote ${path.relative(process.cwd(), out)}`);
    if (result.error) {
      console.error(`Stopped early: ${result.error}`);
      process.exitCode = 1;
    }
  } finally {
    for (const stop of cleanup) stop();
  }
}

async function runInChrome(url) {
  const { chrome, profileDir, cdp } = await launchChrome({ chromePath: option(argv, 'chrome', null), headful: flag('headful') });
  cleanup.push(() => { chrome.kill(); setTimeout(() => fs.rmSync(profileDir, { recursive: true, force: true }), 500); });
  const browser = await cdp.send('Browser.getVersion').catch(() => ({}));
  const { targetId } = await cdp.send('Target.createTarget', { url: 'about:blank' });
  const { sessionId: page } = await cdp.send('Target.attachToTarget', { targetId, flatten: true });
  const done = new Promise((resolve, reject) => {
    cdp.on((msg) => {
      if (msg.sessionId !== page) return;
      if (msg.method === 'Runtime.consoleAPICalled') {
        const text = msg.params.args.map((a) => a.value).join(' ');
        if (text.startsWith(TAG)) resolve(JSON.parse(text.slice(TAG.length)));
      } else if (msg.method === 'Runtime.exceptionThrown') {
        reject(new Error(msg.params.exceptionDetails.exception?.description || msg.params.exceptionDetails.text));
      }
    });
    setTimeout(() => reject(new Error('Timed out')), 60 * 60 * 1000).unref();
  });
  // The page's status line, as progress.
  let last = '';
  const poll = setInterval(async () => {
    const { result } = await cdp.send('Runtime.evaluate', { expression: "(document.querySelector('#progress') || document.querySelector('#log > div:last-child'))?.textContent || ''", returnByValue: true }, page).catch(() => ({ result: {} }));
    if (result.value && result.value !== last) console.error((last = result.value));
  }, 1000);
  await cdp.send('Runtime.enable', {}, page);
  await cdp.send('Page.enable', {}, page);
  await cdp.send('Page.navigate', { url }, page);
  try {
    return { result: await done, browserName: browser.product || null };
  } finally {
    clearInterval(poll);
    cdp.close();
  }
}

main().catch((e) => {
  console.error(e.message);
  process.exitCode = 1;
});
