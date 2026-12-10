import crypto from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { performance } from 'node:perf_hooks';
import { fileURLToPath } from 'node:url';
import { dirname, resolve } from 'node:path';
import { availableParallelism } from 'node:os';
import { Noir } from '@noir-lang/noir_js';
import { Barretenberg, BarretenbergVerifier, Fr, UltraHonkBackend } from '@aztec/bb.js';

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
  --prover-threads N    workers per proving backend (default: 8)
  --verifier-threads N  workers per verifier (default: half the CPUs, up to 64)
  --height N      Merkle path length; must match the compiled circuit
  --signature-circuit PATH    compiled signature circuit JSON
  --accumulator-circuit PATH  compiled accumulator circuit JSON
  --json          output JSON
  --help          show this help`);
  process.exit(0);
}

const here = dirname(fileURLToPath(import.meta.url));
const signatureCircuitPath = options.signatureCircuit
  ? resolve(process.cwd(), options.signatureCircuit)
  : resolve(here, '../circuits/target/pop_circuit.json');
const accumulatorCircuitPath = options.accumulatorCircuit
  ? resolve(process.cwd(), options.accumulatorCircuit)
  : resolve(here, '../accumulator-circuit/target/accumulator_circuit.json');

let api;
let signatureBackend;
let accumulatorBackend;
let signatureVerifier;
let accumulatorVerifier;
try {
  const signatureCircuit = JSON.parse(await readFile(signatureCircuitPath, 'utf8'));
  const accumulatorCircuit = JSON.parse(await readFile(accumulatorCircuitPath, 'utf8'));
  const merklePathParameter = accumulatorCircuit.abi.parameters.find(parameter => parameter.name === 'merkle_path');
  const circuitHeight = merklePathParameter?.type?.length;
  if (circuitHeight !== options.height) {
    throw new Error(`Circuit Merkle path length ${circuitHeight} does not match requested height ${options.height}`);
  }
  api = await Barretenberg.new();
  const signatureNoir = new Noir(signatureCircuit);
  const accumulatorNoir = new Noir(accumulatorCircuit);
  const proverOptions = {
    threads: options.proverThreads,
    crsPath: resolve(here, '.bb-crs'),
  };
  signatureBackend = new UltraHonkBackend(signatureCircuit.bytecode, proverOptions);
  accumulatorBackend = new UltraHonkBackend(accumulatorCircuit.bytecode, proverOptions);
  const generatedInputs = await createInputs(api, options.height);
  const signatureInputs = inputsFor(signatureCircuit, generatedInputs);
  const accumulatorInputs = inputsFor(accumulatorCircuit, generatedInputs);

  let signatureWitness;
  const signatureWitnessMs = await measure(options, async () => {
    ({ witness: signatureWitness } = await signatureNoir.execute(signatureInputs));
  });
  if (!signatureWitness) ({ witness: signatureWitness } = await signatureNoir.execute(signatureInputs));

  let accumulatorWitness;
  const accumulatorWitnessMs = await measure(options, async () => {
    ({ witness: accumulatorWitness } = await accumulatorNoir.execute(accumulatorInputs));
  });
  if (!accumulatorWitness) ({ witness: accumulatorWitness } = await accumulatorNoir.execute(accumulatorInputs));

  let signatureProof;
  const signatureProveMs = await measure(options, async () => {
    signatureProof = await signatureBackend.generateProof(signatureWitness);
  });
  if (!signatureProof) signatureProof = await signatureBackend.generateProof(signatureWitness);

  let accumulatorProof;
  const accumulatorProveMs = await measure(options, async () => {
    accumulatorProof = await accumulatorBackend.generateProof(accumulatorWitness);
  });
  if (!accumulatorProof) accumulatorProof = await accumulatorBackend.generateProof(accumulatorWitness);

  // Derive both verification keys while the proving backends are still alive, so
  // that key generation stays out of the measured verification region. A relying
  // party holds these keys ahead of time; it does not rebuild them per session.
  const signatureVerificationKey = await signatureBackend.getVerificationKey();
  const accumulatorVerificationKey = await accumulatorBackend.getVerificationKey();

  // Release the 8-worker proving pools before creating two verifier pools. The
  // verifiers run concurrently and split up to 128 allocated CPUs between them.
  await signatureBackend.destroy();
  signatureBackend = undefined;
  await accumulatorBackend.destroy();
  accumulatorBackend = undefined;
  const verifierOptions = {
    threads: options.verifierThreads,
    crsPath: resolve(here, '.bb-crs'),
  };
  // BarretenbergVerifier takes the verification key as an argument. UltraHonkBackend
  // .verifyProof() would instead re-derive it from the circuit bytecode on every call,
  // which costs far more than the verification it is meant to measure.
  signatureVerifier = new BarretenbergVerifier(verifierOptions);
  accumulatorVerifier = new BarretenbergVerifier(verifierOptions);

  // Initialize the verifier SRS and worker state outside the measured region.
  let [signatureVerified, accumulatorVerified] = await Promise.all([
    signatureVerifier.verifyUltraHonkProof(signatureProof, signatureVerificationKey),
    accumulatorVerifier.verifyUltraHonkProof(accumulatorProof, accumulatorVerificationKey),
  ]);
  if (!signatureVerified || !accumulatorVerified) throw new Error('Generated proof did not verify');

  const verifyMs = await measure(options, async () => {
    [signatureVerified, accumulatorVerified] = await Promise.all([
      signatureVerifier.verifyUltraHonkProof(signatureProof, signatureVerificationKey),
      accumulatorVerifier.verifyUltraHonkProof(accumulatorProof, accumulatorVerificationKey),
    ]);
    if (!signatureVerified || !accumulatorVerified) throw new Error('Generated proof did not verify');
  });

  const result = {
    configuration: {
      merklePathLength: options.height,
      iterations: options.iterations,
      warmup: options.warmup,
      proverThreads: options.proverThreads,
      verifierThreads: options.verifierThreads,
    },
    signatureWitnessGenerationMs: summarize(signatureWitnessMs),
    accumulatorWitnessGenerationMs: summarize(accumulatorWitnessMs),
    signatureProofGenerationMs: summarize(signatureProveMs),
    accumulatorProofGenerationMs: summarize(accumulatorProveMs),
    verificationMs: summarize(verifyMs),
    signatureProofBytes: signatureProof.proof.length,
    accumulatorProofBytes: accumulatorProof.proof.length,
    proofBytes: signatureProof.proof.length + accumulatorProof.proof.length,
    publicInputs: signatureProof.publicInputs.length + accumulatorProof.publicInputs.length,
    verified: signatureVerified && accumulatorVerified,
  };

  if (options.json) console.log(JSON.stringify(result, null, 2));
  else printResult(result);
} catch (error) {
  if (error?.code === 'ENOENT') {
    console.error(`Compiled circuit not found at ${error.path}. Compile both circuits first.`);
  } else {
    console.error(error);
  }
  process.exitCode = 1;
} finally {
  if (signatureBackend) await signatureBackend.destroy();
  if (accumulatorBackend) await accumulatorBackend.destroy();
  if (signatureVerifier) await signatureVerifier.destroy();
  if (accumulatorVerifier) await accumulatorVerifier.destroy();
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
  if (challengeOffset !== 36) throw new Error('challenge must start at byte 36 of clientDataJSON');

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

  const commitmentRandomness = new Fr(BigInt(`0x${crypto.randomBytes(31).toString('hex')}`));
  const commitment = await keyCommitment(barretenberg, pubKeyX, pubKeyY, commitmentRandomness);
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
    // Only read by circuit artifacts compiled before the fixed-prefix check (the circuit
    // now reads the challenge at byte 36); inputsFor drops it for newer artifacts.
    challenge_offset: challengeOffset,
    commitment_randomness: commitmentRandomness.toString(),
    merkle_path: merklePath.map(String),
    merkle_path_indices: merklePathIndices,
    challenge: Array.from(challenge),
    pub_key_commitment: commitment.toString(),
    merkle_root: merkleRoot.toString(),
  };
}

async function keyCommitment(api, x, y, randomness) {
  const [xHi, xLo] = fieldLimbs(x);
  const [yHi, yLo] = fieldLimbs(y);
  let state = [new Fr(0n), new Fr(0n), new Fr(0n), new Fr(0n)];
  for (const input of [xHi, xLo, yHi, yLo, randomness]) {
    state[0] = fieldAdd(state[0], input);
    state = await api.poseidon2Permutation(state);
  }
  return state[0];
}

function inputsFor(circuit, generatedInputs) {
  const parameterNames = new Set(circuit.abi.parameters.map(parameter => parameter.name));
  return Object.fromEntries(
    Object.entries(generatedInputs).filter(([name]) => parameterNames.has(name)),
  );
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
  const parallelism = availableParallelism();
  const result = {
    iterations: 3,
    warmup: 0,
    proverThreads: Math.min(parallelism, 8),
    verifierThreads: Math.min(Math.max(1, Math.floor(parallelism / 2)), 64),
    height: 20,
    json: false,
    help: false,
    signatureCircuit: null,
    accumulatorCircuit: null,
  };
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--json') result.json = true;
    else if (args[i] === '--help' || args[i] === '-h') result.help = true;
    else if (args[i] === '--iterations') result.iterations = positiveInteger(args[++i], '--iterations');
    else if (args[i] === '--warmup') result.warmup = nonnegativeInteger(args[++i], '--warmup');
    else if (args[i] === '--threads') {
      const threads = positiveInteger(args[++i], '--threads');
      result.proverThreads = threads;
      result.verifierThreads = threads;
    }
    else if (args[i] === '--prover-threads') result.proverThreads = positiveInteger(args[++i], '--prover-threads');
    else if (args[i] === '--verifier-threads') result.verifierThreads = positiveInteger(args[++i], '--verifier-threads');
    else if (args[i] === '--height') result.height = positiveInteger(args[++i], '--height');
    else if (args[i] === '--circuit' || args[i] === '--signature-circuit') {
      const option = args[i];
      result.signatureCircuit = requiredValue(args[++i], option);
    }
    else if (args[i] === '--accumulator-circuit') result.accumulatorCircuit = requiredValue(args[++i], '--accumulator-circuit');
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
  console.log(`Iterations: ${result.configuration.iterations}; warmup: ${result.configuration.warmup}; prover threads: ${result.configuration.proverThreads}; verifier threads: ${result.configuration.verifierThreads} each`);
  printTiming('Signature witness', result.signatureWitnessGenerationMs);
  printTiming('Accumulator witness', result.accumulatorWitnessGenerationMs);
  printTiming('Signature proof', result.signatureProofGenerationMs);
  printTiming('Accumulator proof', result.accumulatorProofGenerationMs);
  printTiming('Verification', result.verificationMs);
  console.log(`Proofs: ${result.proofBytes} bytes total; ${result.publicInputs} public inputs; verified: ${result.verified}`);
}

function printTiming(label, timing) {
  console.log(`${label.padEnd(20)} mean ${timing.mean.toFixed(2)} ms  median ${timing.median.toFixed(2)} ms  min ${timing.min.toFixed(2)} ms  max ${timing.max.toFixed(2)} ms`);
}
