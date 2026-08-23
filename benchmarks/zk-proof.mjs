import crypto from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { performance } from 'node:perf_hooks';
import { fileURLToPath } from 'node:url';
import { dirname, resolve } from 'node:path';
import { availableParallelism } from 'node:os';
import { Noir } from '@noir-lang/noir_js';
import { Barretenberg, Fr, UltraHonkBackend } from '@aztec/bb.js';

const BN254_FIELD_MODULUS = 21888242871839275222246405745257275088548364400416034343698204186575808495617n;
const P256_ORDER = BigInt('0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551');
const HALF_P256_ORDER = P256_ORDER / 2n;
const MAX_AUTH_DATA_LENGTH = 128;
const MAX_CLIENT_DATA_LENGTH = 256;

const options = parseOptions(process.argv.slice(2));
if (options.help) {
  console.log(`Usage: node zk-proof.mjs [options]

  --iterations N  measured runs per operation (default: 3)
  --warmup N      unmeasured runs per operation (default: 0)
  --threads N     Barretenberg worker threads (default: up to 8)
  --height N      Merkle path length; must match the compiled circuit
  --circuit PATH  compiled circuit JSON (default: circuits/target/pop_circuit.json)
  --json          output JSON
  --help          show this help`);
  process.exit(0);
}

const here = dirname(fileURLToPath(import.meta.url));
const circuitPath = options.circuit
  ? resolve(process.cwd(), options.circuit)
  : resolve(here, '../circuits/target/pop_circuit.json');

let api;
let backend;
try {
  const circuit = JSON.parse(await readFile(circuitPath, 'utf8'));
  const merklePathParameter = circuit.abi.parameters.find(parameter => parameter.name === 'merkle_path');
  const circuitHeight = merklePathParameter?.type?.length;
  if (circuitHeight !== options.height) {
    throw new Error(`Circuit Merkle path length ${circuitHeight} does not match requested height ${options.height}`);
  }
  api = await Barretenberg.new();
  const noir = new Noir(circuit);
  backend = new UltraHonkBackend(circuit.bytecode, {
    threads: options.threads,
    // Keep the downloaded proving CRS local to this benchmark package.
    crsPath: resolve(here, '.bb-crs'),
  });
  const generatedInputs = await createInputs(api, options.height);
  const parameterNames = new Set(circuit.abi.parameters.map(parameter => parameter.name));
  const inputs = Object.fromEntries(
    Object.entries(generatedInputs).filter(([name]) => parameterNames.has(name)),
  );

  let witness;
  const witnessMs = await measure(options, async () => {
    ({ witness } = await noir.execute(inputs));
  });

  // Ensure proof timing never includes witness generation, even with zero samples.
  if (!witness) ({ witness } = await noir.execute(inputs));

  let proof;
  const proveMs = await measure(options, async () => {
    proof = await backend.generateProof(witness);
  });
  if (!proof) proof = await backend.generateProof(witness);

  let verified = false;
  const verifyMs = await measure(options, async () => {
    verified = await backend.verifyProof(proof);
    if (!verified) throw new Error('Generated proof did not verify');
  });

  const result = {
    configuration: {
      merklePathLength: options.height,
      iterations: options.iterations,
      warmup: options.warmup,
      threads: options.threads,
    },
    witnessGenerationMs: summarize(witnessMs),
    proofGenerationMs: summarize(proveMs),
    verificationMs: summarize(verifyMs),
    proofBytes: proof.proof.length,
    publicInputs: proof.publicInputs.length,
    verified,
  };

  if (options.json) console.log(JSON.stringify(result, null, 2));
  else printResult(result);
} catch (error) {
  if (error?.code === 'ENOENT' && error?.path === circuitPath) {
    console.error(`Compiled circuit not found at ${circuitPath}. Run "nargo compile" in circuits first.`);
  } else {
    console.error(error);
  }
  process.exitCode = 1;
} finally {
  if (backend) await backend.destroy();
  if (api) await api.destroy();
}

async function createInputs(barretenberg, merklePathLength) {
  const { privateKey, publicKey } = crypto.generateKeyPairSync('ec', { namedCurve: 'P-256' });
  const spki = publicKey.export({ type: 'spki', format: 'der' });
  const uncompressed = spki.subarray(spki.length - 65);
  const pubKeyX = uncompressed.subarray(1, 33);
  const pubKeyY = uncompressed.subarray(33, 65);

  const challenge = crypto.randomBytes(32);
  const encodedChallenge = challenge.toString('base64url');
  const clientData = Buffer.from(JSON.stringify({
    type: 'webauthn.get',
    challenge: encodedChallenge,
    origin: 'https://verena.id',
    crossOrigin: false,
  }));
  const challengeOffset = clientData.toString().indexOf(encodedChallenge);

  const rpIdHash = crypto.createHash('sha256').update('verena.id').digest();
  const authenticatorData = Buffer.concat([rpIdHash, Buffer.from([0x05]), Buffer.alloc(4)]);
  authenticatorData.writeUInt32BE(1, 33);
  const signedData = Buffer.concat([
    authenticatorData,
    crypto.createHash('sha256').update(clientData).digest(),
  ]);
  const signature = normalizeLowS(crypto.sign('SHA256', signedData, {
    key: privateKey,
    dsaEncoding: 'ieee-p1363',
  }));

  const commitment = await keyCommitment(barretenberg, pubKeyX, pubKeyY);
  const merklePath = Array.from({ length: merklePathLength }, (_, i) => new Fr(BigInt(i + 1)));
  const merklePathIndices = Array.from({ length: merklePathLength }, (_, i) => i % 2);
  let merkleRoot = commitment;
  for (let i = 0; i < merklePathLength; i++) {
    merkleRoot = merklePathIndices[i] === 0
      ? await hashTwo(barretenberg, merkleRoot, merklePath[i])
      : await hashTwo(barretenberg, merklePath[i], merkleRoot);
  }

  return {
    pub_key_x: Array.from(pubKeyX),
    pub_key_y: Array.from(pubKeyY),
    signature: Array.from(signature),
    authenticator_data: pad(authenticatorData, MAX_AUTH_DATA_LENGTH),
    auth_data_len: authenticatorData.length,
    client_data_json: pad(clientData, MAX_CLIENT_DATA_LENGTH),
    client_data_json_len: clientData.length,
    challenge_offset: challengeOffset,
    merkle_path: merklePath.map(String),
    merkle_path_indices: merklePathIndices,
    challenge: Array.from(challenge),
    pub_key_commitment: commitment.toString(),
    merkle_root: merkleRoot.toString(),
  };
}

async function keyCommitment(api, x, y) {
  const [xHi, xLo] = fieldLimbs(x);
  const [yHi, yLo] = fieldLimbs(y);
  let state = [new Fr(0n), new Fr(0n), new Fr(0n), new Fr(0n)];
  for (const input of [xHi, xLo, yHi, yLo]) {
    state[0] = fieldAdd(state[0], input);
    state = await api.poseidon2Permutation(state);
  }
  return state[0];
}

async function hashTwo(api, left, right) {
  let state = [left, new Fr(0n), new Fr(0n), new Fr(0n)];
  state = await api.poseidon2Permutation(state);
  state[0] = fieldAdd(state[0], right);
  state = await api.poseidon2Permutation(state);
  return state[0];
}

function fieldAdd(left, right) {
  return new Fr((BigInt(left.toString()) + BigInt(right.toString())) % BN254_FIELD_MODULUS);
}

function fieldLimbs(bytes) {
  let high = 0n;
  let low = 0n;
  for (let i = 0; i < 16; i++) high = high * 256n + BigInt(bytes[i]);
  for (let i = 16; i < 32; i++) low = low * 256n + BigInt(bytes[i]);
  return [high, low];
}

function normalizeLowS(rawSignature) {
  let s = BigInt(`0x${rawSignature.subarray(32).toString('hex')}`);
  if (s <= HALF_P256_ORDER) return rawSignature;
  s = P256_ORDER - s;
  return Buffer.concat([
    rawSignature.subarray(0, 32),
    Buffer.from(s.toString(16).padStart(64, '0'), 'hex'),
  ]);
}

function pad(value, length) {
  if (value.length > length) throw new Error(`Input length ${value.length} exceeds maximum ${length}`);
  return [...value, ...new Array(length - value.length).fill(0)];
}

async function measure({ iterations, warmup }, operation) {
  for (let i = 0; i < warmup; i++) await operation();
  const samples = [];
  for (let i = 0; i < iterations; i++) {
    const start = performance.now();
    await operation();
    samples.push(performance.now() - start);
  }
  return samples;
}

function summarize(samples) {
  const sorted = [...samples].sort((a, b) => a - b);
  const mean = samples.reduce((sum, value) => sum + value, 0) / samples.length;
  const middle = Math.floor(sorted.length / 2);
  const median = sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
  return { mean, median, min: sorted[0], max: sorted.at(-1), samples };
}

function parseOptions(args) {
  const result = {
    iterations: 3,
    warmup: 0,
    threads: Math.min(availableParallelism(), 8),
    height: 20,
    json: false,
    help: false,
    circuit: null,
  };
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--json') result.json = true;
    else if (args[i] === '--help' || args[i] === '-h') result.help = true;
    else if (args[i] === '--iterations') result.iterations = positiveInteger(args[++i], '--iterations');
    else if (args[i] === '--warmup') result.warmup = nonnegativeInteger(args[++i], '--warmup');
    else if (args[i] === '--threads') result.threads = positiveInteger(args[++i], '--threads');
    else if (args[i] === '--height') result.height = positiveInteger(args[++i], '--height');
    else if (args[i] === '--circuit') result.circuit = requiredValue(args[++i], '--circuit');
    else throw new Error(`Unknown option: ${args[i]}`);
  }
  return result;
}

function requiredValue(value, option) {
  if (!value || value.startsWith('--')) throw new Error(`${option} requires a path`);
  return value;
}

function positiveInteger(value, option) {
  const number = Number(value);
  if (!Number.isInteger(number) || number < 1) throw new Error(`${option} must be a positive integer`);
  return number;
}

function nonnegativeInteger(value, option) {
  const number = Number(value);
  if (!Number.isInteger(number) || number < 0) throw new Error(`${option} must be a non-negative integer`);
  return number;
}

function printResult(result) {
  console.log(`ZK benchmark (Merkle path length: ${result.configuration.merklePathLength})`);
  console.log(`Iterations: ${result.configuration.iterations}; warmup: ${result.configuration.warmup}; threads: ${result.configuration.threads}`);
  printTiming('Witness generation', result.witnessGenerationMs);
  printTiming('Proof generation', result.proofGenerationMs);
  printTiming('Verification', result.verificationMs);
  console.log(`Proof: ${result.proofBytes} bytes; ${result.publicInputs} public inputs; verified: ${result.verified}`);
}

function printTiming(label, timing) {
  console.log(`${label.padEnd(20)} mean ${timing.mean.toFixed(2)} ms  median ${timing.median.toFixed(2)} ms  min ${timing.min.toFixed(2)} ms  max ${timing.max.toFixed(2)} ms`);
}
