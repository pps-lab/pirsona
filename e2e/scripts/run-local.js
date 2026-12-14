#!/usr/bin/env node
// Starts the whole deployment on this machine, with nothing outside it:
//
//   PIR service      pir/target/release/pir-server     127.0.0.1:8480
//   app server       server.js                         http://localhost:3400
//   OHTTP relay      scripts/dev-ohttp-relay.js        http://localhost:3401
//
// The app server keeps the credentials (credentials.json), pushes them to the PIR service, and
// accepts the benchmark's software key (ALLOW_UNATTESTED_REGISTRATION=1). The gateway key and the
// relay secret are random per start. Then open http://localhost:3400/bench/e2e, or run
// scripts/bench.js, which starts this itself.
//
//   node scripts/run-local.js [--port 3400] [--pir-port 8480] [--relay-port 3401]
//                             [--profile NAME | --up MBIT --down MBIT --rtt MS]   a constrained link
//                             [--relay-url URL]   an external relay in front of this gateway
//                             [--relay-rtt 20]    round trip (ms) between the local relay and the gateway; 0: none
//                             [--height 20]       credential tree height (20, 22, 24, 26, 28)
//                             [--fill]            a full credential set: 2^height, not only the registered ones
//                             [--public-host HOST]  serve over HTTPS at HOST for another device
//
// --height sets capacity for the app server, PIR service and prover.
// Only registered credentials populate the database, unless --fill is given: the PIR service then
// adds generated credentials on every other leaf (PIR_FILL), so a check runs against a full
// credential set, as in the paper's measurements; the registered ones keep their leaves.
//
// --public-host HOST (e.g. 203-0-113-7.sslip.io) is for a phone: the services listen on 127.0.0.1
// and Caddy (writes Caddyfile.local; run "caddy run --config Caddyfile.local") terminates HTTPS for
// HOST (app), pir.HOST and relay.HOST, in front of the link if there is one (the browser reaches the
// PIR service under HOST itself, which the app forwards; pir.HOST stays for direct access). Safari needs HTTPS for
// WebCrypto and passkeys. See README.md, "On a phone".
//
// With a link, the three services move to the next hundred (3500, 8580, 3501) and the ports above
// are the link's end (scripts/link-shaper.js): what a browser sends to them is shaped.
//
// The local relay reaches the gateway over a hop of its own, on any link profile: --relay-rtt ms
// of round trip (default 20, a relay run by another party close to the server) and no throughput
// cap, through a second link-shaper proxy on the app's port plus 200 (3600).
const crypto = require('crypto');
const fs = require('fs');
const path = require('path');
const { spawn } = require('child_process');
const { shape, linkFromArgs, describe } = require('./link-shaper');

const root = path.join(__dirname, '..');
// Round trip between the local relay and the gateway, ms: a relay run by another party close to
// the server. No throughput cap on that hop.
const RELAY_RTT_MS = 20;

function option(argv, name, fallback) {
  const i = argv.indexOf(`--${name}`);
  return i >= 0 ? argv[i + 1] : fallback;
}

async function waitFor(what, check, timeoutMs, failed = () => null) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    if (failed()) throw new Error(`${failed()} stopped while starting (is its port in use? run with --verbose, or pick other ports)`);
    try {
      if (await check()) return;
    } catch (_) { /* not up yet */ }
    if (Date.now() > deadline) throw new Error(`${what} not ready after ${timeoutMs / 1000}s`);
    await new Promise((r) => setTimeout(r, 500));
  }
}

// HTTPS for the phone: Caddy gets the certificates for HOST, pir.HOST and relay.HOST and forwards
// them to the (shaped) local ports; with suitePort also suite.HOST, the phone suite's page
// (scripts/suite.js), which is not shaped and stays up while the deployment restarts.
function writeCaddyfile({ publicHost, port = 3400, pirPort = 8480, relayPort = 3401, relayUrl = null, suitePort = null }) {
  const site = (host, target) => `${host} {\n  reverse_proxy 127.0.0.1:${target}\n}\n`;
  fs.writeFileSync(path.join(root, 'Caddyfile.local'),
    site(publicHost, port) + site(`pir.${publicHost}`, pirPort) + (relayUrl ? '' : site(`relay.${publicHost}`, relayPort))
    + (suitePort ? site(`suite.${publicHost}`, suitePort) : ''));
}

// Starts the three processes and resolves once a presence check can run:
// { url, relayUrl, stop() }. `quiet` keeps the children's output off the terminal.
async function start({ port = 3400, pirPort = 8480, relayPort = 3401, relayUrl = null, relayRtt = RELAY_RTT_MS, link = null, quiet = false, height = 20, fill = false, publicHost = null, suitePort = null } = {}) {
  // The ports the browser uses, and the ones the services listen on behind the link.
  const pub = { port, pirPort, relayPort };
  // Where the local relay sends its requests: the gateway behind the relay's own hop, if any.
  const relayHop = !relayUrl && relayRtt > 0 ? { up: null, down: null, rtt: relayRtt } : null;
  const relayHopPort = pub.port + 200;
  if (link) [port, pirPort, relayPort] = [port + 100, pirPort + 100, relayPort + 100];
  const pirBinary = path.join(root, 'pir', 'target', 'release', 'pir-server');
  for (const f of [pirBinary, path.join(root, 'pir/pkg/web/pop_pir.js'), path.join(root, 'vega/pkg/node/pop_vega.js'),
    path.join(root, 'vega/pkg/native/pop_vega.node'), path.join(root, 'vega/pkg/web/pop_vega.js'), path.join(root, 'widget/dist/widget.min.js')]) {
    if (!fs.existsSync(f)) throw new Error(`missing ${path.relative(root, f)}: run "npm install && npm run build" in e2e/ first`);
  }

  const pirToken = crypto.randomBytes(24).toString('hex');
  const relaySecret = crypto.randomBytes(24).toString('hex');
  const localRelay = publicHost ? `https://relay.${publicHost}` : `http://localhost:${pub.relayPort}`;
  // The PIR service as the browser reaches it: under the app's own origin (the app forwards
  // /v1/pir/*, PIR_PROXY), so a direct request needs no CORS preflight and no second connection.
  const pirPublic = publicHost ? `https://${publicHost}` : `http://localhost:${pub.port}`;
  if (publicHost) writeCaddyfile({ publicHost, ...pub, relayUrl, suitePort });
  const heightEnv = { TREE_HEIGHT: String(height) };
  const children = [];
  const run = (name, cmd, args, env) => {
    const child = spawn(cmd, args, { cwd: root, env: { ...process.env, ...env }, stdio: ['ignore', 'pipe', 'pipe'] });
    const tail = [];
    const log = (chunk) => {
      const text = String(chunk).replace(/^(?=.)/gm, `[${name}] `);
      if (!quiet) process.stderr.write(text);
      tail.push(text);
      if (tail.length > 40) tail.shift();
    };
    child.stdout.on('data', log);
    child.stderr.on('data', log);
    child.on('exit', (code) => {
      if (stopping) return;
      dead = dead || name;
      if (quiet) process.stderr.write(tail.join(''));
      console.error(`[${name}] exited with code ${code}`);
    });
    children.push(child);
    return child;
  };
  let stopping = false;
  let dead = null;
  let shaper = null;
  let relayShaper = null;
  const stop = () => {
    stopping = true;
    if (shaper) shaper.close();
    if (relayShaper) relayShaper.close();
    for (const c of children) c.kill('SIGTERM');
  };

  try {
    run('pir', pirBinary, [], {
      PIR_ADMIN_TOKEN: pirToken, PIR_HEIGHT: String(height), PIR_BIND: `127.0.0.1:${pirPort}`,
      ...(fill ? { PIR_FILL: 'full' } : {}),
    });
    run('app', process.execPath, ['server.js'], {
      ...heightEnv,
      ...(publicHost ? { TRUST_PROXY: '1' } : {}),
      PORT: String(port),
      ALLOW_UNATTESTED_REGISTRATION: '1',
      PIR_URL: pirPublic,
      PIR_PROXY: '1',
      PIR_INTERNAL_URL: `http://127.0.0.1:${pirPort}`,
      PIR_ADMIN_TOKEN: pirToken,
      OHTTP_SEED: crypto.randomBytes(32).toString('hex'),
      OHTTP_RELAY_SECRET: relaySecret,
      OHTTP_RELAY_URL: relayUrl || localRelay,
    });
    if (!relayUrl) {
      if (relayHop) relayShaper = await shape(relayHop, [{ listenPort: relayHopPort, targetPort: port }]);
      run('relay', process.execPath, ['scripts/dev-ohttp-relay.js', '--port', String(relayPort), '--gateway', `http://127.0.0.1:${relayHop ? relayHopPort : port}/ohttp/gateway`],
        { OHTTP_RELAY_SECRET: relaySecret });
    } else if (!quiet) {
      console.error(`[relay] external relay ${relayUrl}: configure it with header X-Relay-Secret: ${relaySecret}`);
    }

    const url = publicHost ? `https://${publicHost}` : `http://localhost:${pub.port}`;
    await waitFor('app server', async () => (await fetch(`http://127.0.0.1:${port}/v1/merkle-root`)).ok, 120_000, () => dead);
    // The PIR service answers once it has the app's snapshot of the credential set.
    await waitFor('PIR service', async () => {
      const info = await (await fetch(`http://127.0.0.1:${pirPort}/v1/pir/info`)).json();
      return info.ready === true;
    }, 6 * 3600_000, () => dead); // allow time to build a large credential snapshot
    // With --fill the service is ready once the fill is built; wait until it has our credentials too.
    if (fill) {
      await waitFor('PIR sync', async () => {
        const { sync } = await (await fetch(`http://127.0.0.1:${port}/v1/pir`)).json();
        return sync.synced === true && sync.fill > 0;
      }, 3600_000, () => dead);
    }
    if (link) {
      shaper = await shape(link, [
        { listenPort: pub.port, targetPort: port },
        { listenPort: pub.pirPort, targetPort: pirPort },
        ...(relayUrl ? [] : [{ listenPort: pub.relayPort, targetPort: relayPort }]),
      ]);
    }
    return { url, relayUrl: relayUrl || localRelay, relayHop, stop, height, fill, appPort: port, publicHost };
  } catch (e) {
    stop();
    throw e;
  }
}

module.exports = { start, option, writeCaddyfile, RELAY_RTT_MS };

if (require.main === module) {
  const argv = process.argv.slice(2);
  const { link } = linkFromArgs(argv);
  start({
    link,
    port: Number(option(argv, 'port', 3400)),
    pirPort: Number(option(argv, 'pir-port', 8480)),
    relayPort: Number(option(argv, 'relay-port', 3401)),
    relayUrl: option(argv, 'relay-url', null),
    relayRtt: Number(option(argv, 'relay-rtt', RELAY_RTT_MS)),
    height: Number(option(argv, 'height', 20)),
    fill: argv.includes('--fill'),
    publicHost: option(argv, 'public-host', null),
  }).then(({ url, stop, height, fill, relayHop }) => {
    console.log(`\nLink: ${describe(link)}; relay to gateway: ${relayHop ? `${relayHop.rtt} ms round trip` : 'no added delay'}; tree height ${height}${fill ? `, filled with 2^${height} credentials` : ''}`);
    if (argv.includes('--public-host')) console.log('HTTPS: run "caddy run --config Caddyfile.local" in e2e/ (ports 80 and 443 open)');
    console.log(`Ready. Bench page: ${url}/bench/e2e   (through the relay: ${url}/bench/e2e?pirsona_ohttp=1)`);
    for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => { stop(); setTimeout(() => process.exit(0), 300); });
  }).catch((e) => {
    console.error(e.message);
    process.exit(1);
  });
}
