// Headless Chrome over the DevTools protocol, for the benchmark runners (bench.js, proofs.js), and
// the description of the machine they ran on.
const fs = require('fs');
const os = require('os');
const path = require('path');
const { spawn, execFileSync } = require('child_process');

function findChrome(given) {
  const candidates = [
    given, process.env.CHROME_PATH,
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    '/Applications/Chromium.app/Contents/MacOS/Chromium',
    '/usr/bin/google-chrome', '/usr/bin/google-chrome-stable', '/usr/bin/chromium', '/usr/bin/chromium-browser',
  ].filter(Boolean);
  const found = candidates.find((p) => fs.existsSync(p));
  if (!found) throw new Error('Chrome not found: pass --chrome PATH or set CHROME_PATH');
  return found;
}

// A DevTools protocol connection to the browser, with every target attached "flat" (one socket,
// messages tagged with a session id).
async function connect(wsUrl) {
  const ws = new WebSocket(wsUrl);
  await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = () => reject(new Error('Could not connect to Chrome')); });
  let nextId = 1;
  const pending = new Map();
  const listeners = [];
  ws.onmessage = ({ data }) => {
    const msg = JSON.parse(data);
    if (msg.id) {
      const p = pending.get(msg.id);
      pending.delete(msg.id);
      if (p) (msg.error ? p.reject(new Error(`${p.method}: ${msg.error.message}`)) : p.resolve(msg.result));
    } else {
      for (const l of listeners) l(msg);
    }
  };
  return {
    send(method, params = {}, sessionId) {
      const id = nextId++;
      ws.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
      return new Promise((resolve, reject) => pending.set(id, { resolve, reject, method }));
    },
    on(listener) { listeners.push(listener); },
    close() { ws.close(); },
  };
}

// Starts Chrome (headless unless `headful`) with a fresh profile; resolves to
// { chrome, profileDir, cdp } once the DevTools connection is up.
async function launchChrome({ chromePath = null, headful = false } = {}) {
  const profileDir = fs.mkdtempSync(path.join(os.tmpdir(), 'pirsona-bench-chrome-'));
  const chrome = spawn(findChrome(chromePath), [
    ...(headful ? [] : ['--headless=new']),
    '--remote-debugging-port=0', `--user-data-dir=${profileDir}`,
    '--no-first-run', '--no-default-browser-check', '--disable-background-timer-throttling',
    '--disable-renderer-backgrounding', '--disable-backgrounding-occluded-windows',
    // Chrome refuses to start its sandbox as root, which is how a container runs it.
    ...(process.getuid && process.getuid() === 0 ? ['--no-sandbox'] : []),
    ...(process.env.CHROME_FLAGS ? process.env.CHROME_FLAGS.split(/\s+/).filter(Boolean) : []),
    'about:blank',
  ], { stdio: 'ignore' });
  const portFile = path.join(profileDir, 'DevToolsActivePort');
  for (let i = 0; !fs.existsSync(portFile); i++) {
    if (i > 100) { chrome.kill(); throw new Error('Chrome did not start'); }
    await new Promise((r) => setTimeout(r, 100));
  }
  const [port, browserPath] = fs.readFileSync(portFile, 'utf8').trim().split('\n');
  const cdp = await connect(`ws://127.0.0.1:${port}${browserPath}`);
  return { chrome, profileDir, cdp };
}

function environment(browser) {
  let commit = null;
  try {
    commit = execFileSync('git', ['rev-parse', '--short', 'HEAD'], { cwd: __dirname, stdio: ['ignore', 'pipe', 'ignore'] }).toString().trim();
  } catch (_) { /* not a checkout */ }
  const cpus = os.cpus();
  return {
    date: new Date().toISOString(), commit, browser, node: process.version,
    os: `${os.type()} ${os.release()}`, arch: os.arch(),
    cpu: cpus[0]?.model || null, cores: cpus.length, memoryGB: Math.round(os.totalmem() / 2 ** 30),
  };
}

module.exports = { launchChrome, connect, findChrome, environment };
