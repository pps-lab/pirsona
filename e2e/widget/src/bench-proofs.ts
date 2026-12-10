/**
 * Proving benchmark (public/bench-proofs.html, /bench/proofs): the Vega proofs of a presence
 * check on this device, per tree height, without the rest of the system.
 *
 * Per height, a fresh prover worker (the same /vega-worker.js and wasm the widget uses) loads the
 * wasm and derives the keys; then one cold proof pair and `iterations` timed pairs: the signature
 * half and the accumulator half, linked by one blind as in the widget. The assertion is real (the
 * mock passkey signs it with WebCrypto) and the Merkle path synthetic, so no server state is
 * needed: the accumulator proof's cost depends on the path length only.
 *
 * The results have the shape scripts/plots/gen_plot_data.py reads (one record per height, with
 * signatureProofMs / accumulatorProofMs as {mean, median, min, max, samples}). Verification is
 * the relying party's and measured natively (vega/core/examples/bench_split.rs).
 *
 * Query: heights=20,22,24,26,28  iterations=10  threads=4  device=NAME  autostart=1
 *        report=1 (post the result to /bench/results, scripts/proofs.js --external)
 *        suite=ORIGIN&suiteJob=N (then go back to the phone suite, scripts/suite.js)
 */
import { VegaProofStrategy, type ProofHalf } from './proof/vegaproof';
import { createMockPasskey, mockAuthenticate } from './auth/mock-passkey';
import type { WebAuthnCredential } from './proof/types';

const params = new URLSearchParams(location.search);
const $ = <T extends HTMLElement = HTMLElement>(sel: string) => document.querySelector(sel) as T;

interface Stats { mean: number; median: number; min: number; max: number; samples: number[] }
const round = (x: number) => Math.round(x * 100) / 100;
function stats(samples: number[]): Stats {
  const s = [...samples].sort((a, b) => a - b);
  const mid = s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2;
  return { mean: round(s.reduce((a, b) => a + b, 0) / s.length), median: round(mid), min: round(s[0]), max: round(s[s.length - 1]), samples: samples.map(round) };
}

function fromB64url(s: string): Uint8Array {
  const b64 = s.replace(/-/g, '+').replace(/_/g, '/');
  return Uint8Array.from(atob(b64 + '='.repeat((4 - (b64.length % 4)) % 4)), c => c.charCodeAt(0));
}

/** A WebAuthn assertion by the software key over a random 32-byte challenge, with a synthetic path. */
async function syntheticCredential(depth: number): Promise<WebAuthnCredential> {
  const key = await createMockPasskey();
  const challenge = crypto.getRandomValues(new Uint8Array(32));
  const b64 = btoa(String.fromCharCode(...challenge)).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  const a = await mockAuthenticate(key, { challenge: b64 });
  return {
    credentialId: key.credentialId,
    authenticatorData: fromB64url(a.response.authenticatorData),
    clientDataJSON: fromB64url(a.response.clientDataJSON),
    signature: fromB64url(a.response.signature),
    challenge,
    pubKeyX: fromB64url(key.x),
    pubKeyY: fromB64url(key.y),
    merkleRoot: '',
    merklePath: Array.from({ length: depth }, (_, i) => '0x' + (i + 1).toString(16).padStart(64, '0')),
    merklePathIndices: Array.from({ length: depth }, (_, i) => i % 2),
  };
}

function log(text: string, err = false) {
  const el = $('#progress');
  el.textContent = text;
  el.classList.toggle('err', err);
}

let stayedVisible = true;
document.addEventListener('visibilitychange', () => { if (document.visibilityState !== 'visible') stayedVisible = false; });

async function measureHeight(depth: number, iterations: number, threads: number, device: string | null) {
  const strategy = new VegaProofStrategy('/vega-worker.js', depth, threads);
  try {
    await strategy.init();
    const t = strategy.timings!;
    const credential = await syntheticCredential(depth);
    const pair = async () => {
      const blind = VegaProofStrategy.newBlind();
      const sig: ProofHalf = await strategy.proveSignature(credential, blind);
      const acc: ProofHalf = await strategy.proveAccumulator(credential, blind);
      return { sig, acc };
    };
    const cold = await pair();
    const sigMs: number[] = [];
    const accMs: number[] = [];
    for (let i = 0; i < iterations; i++) {
      log(`2^${depth}: proof ${i + 1} of ${iterations}`);
      const { sig, acc } = await pair();
      sigMs.push(sig.proveMs);
      accMs.push(acc.proveMs);
    }
    return {
      ...(device ? { device } : {}),
      prover: 'vega', mode: 'synthetic', vegaForm: 'split',
      threads: t.threads ?? threads, iterations, merklePathLength: depth,
      wasmLoadMs: t.wasmLoadMs, setupMs: t.setupMs,
      signatureProofColdMs: cold.sig.proveMs, signatureProofMs: stats(sigMs),
      accumulatorProofColdMs: cold.acc.proveMs, accumulatorProofMs: stats(accMs),
      signatureProofBytes: cold.sig.proof.length, accumulatorProofBytes: cold.acc.proof.length,
      proofBytes: cold.sig.proof.length + cold.acc.proof.length,
      verified: 'native', crossOriginIsolated: self.crossOriginIsolated, stayedVisible,
      hardwareConcurrency: navigator.hardwareConcurrency, userAgent: navigator.userAgent,
      date: new Date().toISOString(),
    };
  } finally {
    await strategy.destroy();
  }
}

function render(results: any[]) {
  const rows = results.map(r => `<tr><td>2<sup>${r.merklePathLength}</sup></td><td>${r.threads}</td><td>${r.setupMs}</td>`
    + `<td>${r.signatureProofMs.median}</td><td>${r.accumulatorProofMs.median}</td>`
    + `<td>${Math.round(r.signatureProofMs.median + r.accumulatorProofMs.median)}</td><td>${(r.proofBytes / 1000).toFixed(1)}</td></tr>`).join('');
  $('#results').innerHTML = results.length ? `<table><thead><tr><th>Tree</th><th>Threads</th><th>Setup (ms)</th><th>Signature proof (ms)</th>`
    + `<th>Accumulator proof (ms)</th><th>Both (ms)</th><th>Proof size (kB)</th></tr></thead><tbody>${rows}</tbody></table>` : '';
}

// On a device (?report=1) the browser may reload the page in the middle of a series: iOS Safari
// does when it runs short of memory, which a rotation of the phone can set off. With ?autostart=1
// the series would then start over. What is finished is kept in localStorage under this page's
// address (one per series) and taken up again after a reload; `pageLoads` in the result says how
// often that happened.
const SAVE_KEY = 'pirsona-bench-progress:' + location.pathname + location.search;
const resumable = params.get('report') === '1';
function loadProgress(): { done: any[]; pageLoads: number } {
  if (!resumable) return { done: [], pageLoads: 1 };
  try { const p = JSON.parse(localStorage.getItem(SAVE_KEY) || 'null'); if (p && Array.isArray(p.done)) return p; } catch { /* start afresh */ }
  return { done: [], pageLoads: 0 };
}
function saveProgress(done: any[], pageLoads: number) {
  if (resumable) try { localStorage.setItem(SAVE_KEY, JSON.stringify({ done, pageLoads })); } catch { /* storage full or off */ }
}
function clearProgress() { try { localStorage.removeItem(SAVE_KEY); } catch { /* nothing kept */ } }

let results: any[] = [];

async function start() {
  const heights = $<HTMLInputElement>('#heights').value.split(/[\s,]+/).filter(Boolean).map(Number);
  const iterations = Number($<HTMLInputElement>('#iterations').value) || 10;
  const threads = Number($<HTMLInputElement>('#threads').value) || 1;
  const device = params.get('device');
  $<HTMLButtonElement>('#start').disabled = true;
  $<HTMLButtonElement>('#export').disabled = true;
  const progress = loadProgress();
  const pageLoads = progress.pageLoads + 1;
  results = progress.done;
  saveProgress(results, pageLoads);
  render(results);
  let error: string | null = null;
  try {
    if (threads > 1 && !self.crossOriginIsolated) throw new Error('This page is not cross-origin isolated, so the prover cannot use threads (set threads to 1).');
    for (const depth of heights) {
      if (results.some(r => r.merklePathLength === depth)) continue;   // measured before a reload
      log(`2^${depth}: loading the prover and deriving its keys…`);
      results.push(await measureHeight(depth, iterations, threads, device));
      saveProgress(results, pageLoads);
      render(results);
    }
    log(`Done: ${heights.length} tree height${heights.length === 1 ? '' : 's'}, ${iterations} proofs each.`);
  } catch (e: any) {
    error = e?.message || String(e);
    log(error!, true);
  }
  console.log('[bench-proofs] ' + JSON.stringify({ results, error }));
  $<HTMLButtonElement>('#start').disabled = false;
  $<HTMLButtonElement>('#export').disabled = !results.length;
  if (params.get('report') === '1') await report({ results, error, pageLoads });
}

// Hands the result to the server (scripts/proofs.js --external picks it up there); in a suite the
// page then goes back to the suite's page for the next series.
async function report(body: { results: any[]; error: string | null; pageLoads: number }) {
  const res = await fetch('/bench/results', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) }).catch(() => null);
  if (!res?.ok) { log('Could not send the results to the server.', true); return; }
  clearProgress();
  const suite = params.get('suite');
  if (suite) {
    log('Results sent; back to the suite…');
    await new Promise(r => setTimeout(r, 1500));
    location.href = `${suite}/?after=${encodeURIComponent(params.get('suiteJob') || '')}`;
  } else {
    log($('#progress').textContent + ' Results sent to the server.');
  }
}

function download() {
  const blob = new Blob([JSON.stringify(results, null, 2) + '\n'], { type: 'application/json' });
  const a = document.createElement('a');
  a.href = URL.createObjectURL(blob);
  a.download = `${params.get('device') || 'device'}_vega_prove_results.json`;
  a.click();
}

async function keepAwake() {
  try {
    const lock = await (navigator as any).wakeLock?.request('screen');
    document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'visible' && lock?.released) keepAwake(); }, { once: true });
  } catch { /* not supported */ }
}

function init() {
  for (const id of ['heights', 'iterations', 'threads']) if (params.get(id)) $<HTMLInputElement>('#' + id).value = params.get(id)!;
  if (!params.get('threads')) $<HTMLInputElement>('#threads').value = String(Math.min(4, navigator.hardwareConcurrency || 1));
  $('#isolation').textContent = self.crossOriginIsolated ? `cross-origin isolated, ${navigator.hardwareConcurrency} logical cores` : 'not cross-origin isolated: one prover thread only';
  $('#start').addEventListener('click', start);
  $('#export').addEventListener('click', download);
  if (params.get('report') === '1') keepAwake();
  if (params.get('autostart') === '1') start();
}

init();
