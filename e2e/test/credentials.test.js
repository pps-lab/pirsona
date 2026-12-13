// Storage accepts only ES256 P-256 credentials, including records loaded from disk.
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const { isoCBOR, cose } = require('@simplewebauthn/server/helpers');
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pirsona-p256-store-'));
process.env.CREDENTIALS_FILE = path.join(dir, 'credentials.json');
const db = require('../credentials');
const pair = crypto.createECDH('prime256v1');
pair.generateKeys();
const point = pair.getPublicKey();
const x = point.subarray(1, 33), y = point.subarray(33);
const encode = (alg, crv, qx = x, qy = y) => Buffer.from(isoCBOR.encode(new Map([
  [cose.COSEKEYS.kty, cose.COSEKTY.EC2], [cose.COSEKEYS.alg, alg],
  [cose.COSEKEYS.crv, crv], [cose.COSEKEYS.x, qx], [cose.COSEKEYS.y, qy],
])));
const valid = encode(cose.COSEALG.ES256, cose.COSECRV.P256);
const unsupported = [
  encode(-8, cose.COSECRV.P256),
  encode(cose.COSEALG.ES256, 8),
  encode(cose.COSEALG.ES256, cose.COSECRV.P256, Buffer.alloc(32), Buffer.alloc(32)),
  encode(cose.COSEALG.ES256, cose.COSECRV.P256, Buffer.alloc(48), Buffer.alloc(48)),
];
for (const key of unsupported) {
  assert.throws(() => db.saveCredential('invalid', Buffer.from([1]), key, 0));
  assert.equal(db.getAllCredentials().length, 0);
  assert.equal(fs.existsSync(process.env.CREDENTIALS_FILE), false);
}
assert.deepEqual(db.saveCredential('valid', Buffer.from([2]), valid, 0), { leafIndex: 0 });
const coords = db.credentialP256Coords(valid);
assert.deepEqual(Buffer.from(coords.x), x);
assert.deepEqual(Buffer.from(coords.y), y);
assert.equal(db.getAllCredentials().length, 1);
const load = () => spawnSync(process.execPath, ['-e', 'require(process.argv[1])', require.resolve('../credentials')], { env: process.env, encoding: 'utf8' });
assert.equal(load().status, 0, 'valid stored credentials must reload');
const stored = JSON.parse(fs.readFileSync(process.env.CREDENTIALS_FILE));
stored.credentials[0].publicKey = unsupported[0].toString('base64url');
fs.writeFileSync(process.env.CREDENTIALS_FILE, JSON.stringify(stored));
const rejected = load();
assert.notEqual(rejected.status, 0);
assert.match(rejected.stderr, /Only P-256/);
console.log('P-256-only credential storage passed');
