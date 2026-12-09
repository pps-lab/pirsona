// A constrained link between the browser and the deployment, on one machine and without
// privileges: a TCP proxy in front of each service that caps the throughput of each direction and
// delays what passes. The browser talks to the proxies' ports; everything it sends shares one
// uplink and everything it receives one downlink, as on a real access link.
//
//   up, down   Mbit/s (null: no cap)
//   rtt        round-trip time in ms: half is added in each direction, and a new connection
//              waits one round trip before its first byte moves (the TCP handshake)
//
// Bytes wait in the sender's socket buffers while the link is busy, so a browser sees its upload
// "sent" up to a few hundred kilobytes early; the time until the response is the link's.
const net = require('net');

// Throughput in Mbit/s each way, round-trip time in ms.
const PROFILES = {
  unshaped: null,
  paper: { up: 80, down: 80, rtt: 50 },          // the paper's network estimate
  fixed: { up: 50, down: 50, rtt: 50 },          // global fixed-broadband median uplink
  mobile: { up: 13.5, down: 13.5, rtt: 50 },     // global mobile median uplink
  constrained: { up: 10, down: 10, rtt: 100 },      // the constrained link of the end-to-end figures
  slow: { up: 5, down: 5, rtt: 50 },
};

const PIECE = 8 * 1024;          // bytes released at a time
const BACKLOG_MS = 40;           // how far ahead one direction may be booked before its sources pause

// One direction of the link: pieces leave in order at `mbit`, then take `delayMs` to arrive.
function direction(mbit, delayMs) {
  const msPerByte = mbit ? 8 / (mbit * 1000) : 0;
  let free = 0; // when the link has sent everything booked so far
  return {
    // Books `chunk` from `source`; `arrive()` runs once per piece as it reaches the far end, in an
    // order that may differ from the booking by a timer tick, so the caller keeps its own queue.
    // Returns the pieces.
    send(chunk, source, arrive) {
      const pieces = [];
      for (let at = 0; at < chunk.length; at += PIECE) {
        const piece = chunk.subarray(at, at + PIECE);
        const now = performance.now();
        free = Math.max(free, now) + piece.length * msPerByte;
        setTimeout(arrive, free - now + delayMs);
        pieces.push(piece);
      }
      const ahead = free - performance.now();
      if (ahead > BACKLOG_MS) {
        source.pause();
        setTimeout(() => source.resume(), ahead - BACKLOG_MS / 2);
      }
      return pieces;
    },
  };
}

// Proxies listenPort → 127.0.0.1:targetPort for every { listenPort, targetPort } in `routes`,
// all over one link. Resolves to { close() } once every proxy listens.
async function shape(link, routes) {
  const up = direction(link.up, (link.rtt || 0) / 2);
  const down = direction(link.down, (link.rtt || 0) / 2);
  const servers = [];
  const sockets = new Set();
  for (const { listenPort, targetPort } of routes) {
    const server = net.createServer((client) => {
      const target = net.connect({ host: '127.0.0.1', port: targetPort });
      for (const s of [client, target]) {
        sockets.add(s);
        s.setNoDelay(true);
        s.on('error', () => {});
        s.on('close', () => sockets.delete(s));
      }
      client.pause();
      setTimeout(() => client.resume(), link.rtt || 0); // the handshake's round trip
      const pipe = (from, to, dir) => {
        // What is on the link towards `to`, oldest first; null marks the end of the stream.
        const inFlight = [];
        const arrive = () => {
          const piece = inFlight.shift();
          if (to.destroyed) return;
          if (piece === null) to.end();
          else to.write(piece);
        };
        from.on('data', (chunk) => inFlight.push(...dir.send(chunk, from, arrive)));
        from.on('end', () => {
          inFlight.push(null);
          dir.send(Buffer.alloc(1), from, arrive); // books the close behind the last piece
        });
        from.on('close', () => setTimeout(() => to.destroy(), 30_000).unref());
      };
      pipe(client, target, up);
      pipe(target, client, down);
    });
    await new Promise((resolve, reject) => {
      server.once('error', reject);
      server.listen(listenPort, resolve);
    });
    servers.push(server);
  }
  return {
    close() {
      for (const s of servers) s.close();
      for (const s of sockets) s.destroy();
    },
  };
}

// Reads --profile NAME or --up/--down/--rtt from argv: { name, link } (link null when unshaped).
function linkFromArgs(argv) {
  const option = (name) => (argv.includes(`--${name}`) ? argv[argv.indexOf(`--${name}`) + 1] : null);
  if (option('up') || option('down') || option('rtt')) {
    return { name: 'custom', link: { up: Number(option('up')) || null, down: Number(option('down')) || null, rtt: Number(option('rtt')) || 0 } };
  }
  const name = option('profile') || 'unshaped';
  if (!(name in PROFILES)) throw new Error(`Unknown profile ${name}; one of ${Object.keys(PROFILES).join(', ')}`);
  return { name, link: PROFILES[name] };
}

const describe = (link) => (link ? `${link.up ?? '∞'} Mbit/s up, ${link.down ?? '∞'} Mbit/s down, ${link.rtt} ms round trip` : 'unshaped');

module.exports = { PROFILES, shape, linkFromArgs, describe };
