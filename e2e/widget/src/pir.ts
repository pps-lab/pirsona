/**
 * Private key and Merkle-path retrieval (keyword PIR + TreePIR, see pir/). Drives the wasm client
 * in a module worker and talks to the PIR service directly; the server never learns which
 * credential is about to prove. Returns the same shape as the /v1/pubkeys directory lookup.
 *
 * The client's public parameters (~7 MB at height 20) are the slow part of the exchange, so
 * `upload()` sends them on their own (`/v1/pir/params`) as soon as the visitor touches the widget;
 * round 1 then carries only the keyword queries, and round 2 fetches the path. When nothing was
 * uploaded ahead of time, round 1 carries the parameters as well. The service keeps them between
 * the rounds and drops them on round 2; a round the service cannot match to parameters gets HTTP
 * 410, and the client re-sends them with it.
 */

import { timedPost } from './core/timed-post';
import type { RelayTiming } from './core/ohttp';

export interface PirConfig {
  url: string;
  height: number;
}

export interface PirKeyData {
  pubKeyX: Uint8Array;
  pubKeyY: Uint8Array;
  merkleRoot: string;
  merklePath: string[];
  merklePathIndices: number[];
  leafIndex: number;
  epoch: number;
}

export interface PirRoundTiming {
  /** when the round began (encoding the request), performance.now() of the page */
  start: number;
  /** when the request carrying the body began (the last one, after a 410 retry) */
  postStart: number;
  /** round trip including encoding and decoding */
  ms: number;
  /** the fetch alone */
  fetchMs: number;
  /** sending the request body, the main cost of round 1 on a slow uplink */
  uploadMs: number | null;
  up: number;
  down: number;
  status: number;
  /** the service's own timings (Server-Timing header), e.g. "queued;dur=0, answer;dur=120" */
  serverTiming: string | null;
}

export interface PirTimings {
  wasmLoadMs: number;
  keygenMs: number;
  wasm: { durationMs: number; transfer: number | null; body: number | null; cached: boolean } | null;
  /** when the wasm load and key generation began, wall-clock ms (from the worker) */
  wasmStart: number;
  keygenStart: number;
  /** the parameters uploaded ahead of round 1 (`upload()`), when that happened */
  params: PirRoundTiming;
  /** how long round 1 waited for the early upload to finish */
  paramsWaitMs: number;
  lookupMs: number;
  pathMs: number;
  decodeMs: number;
  /** each round's decode in the worker: wall-clock start and duration */
  decodes: { round: 'lookup' | 'path'; start: number; ms: number }[];
  uploadBytes: number;
  lookup: PirRoundTiming;
  path: PirRoundTiming;
  candidates: number;
}

// Long enough for the ~7 MB parameter upload on a slow or lossy uplink. Through the relay, its First
// Byte Timeout (60 s, ohttp-plan.md) ends a request sooner.
const REQUEST_TIMEOUT_MS = 600_000;

interface PirResponse { status: number; bytes: Uint8Array; fetchMs: number; uploadMs: number | null; serverTiming: string | null; postStart: number }

export class PirRetriever {
  timings: Partial<PirTimings> = {};
  private worker: Worker | null = null;
  private nextId = 0;
  private pending = new Map<number, { resolve: (v: any) => void; reject: (e: Error) => void }>();
  private initPromise: Promise<void> | null = null;
  private uploadPromise: Promise<void> | null = null;

  constructor(private cfg: PirConfig, private workerUrl = '/pir-worker.js') {}

  private call(msg: Record<string, unknown>, transfer: Transferable[] = []): Promise<any> {
    if (!this.worker) {
      this.worker = new Worker(this.workerUrl, { type: 'module' });
      this.worker.onmessage = ({ data }) => {
        const p = this.pending.get(data.id);
        if (!p) return;
        this.pending.delete(data.id);
        if (data.ok) p.resolve(data.result);
        else p.reject(new Error(data.error));
      };
      this.worker.onerror = (e) => {
        for (const p of this.pending.values()) p.reject(new Error(e.message || 'PIR worker failed'));
        this.pending.clear();
      };
    }
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.worker!.postMessage({ id, height: this.cfg.height, ...msg }, transfer);
    });
  }

  /** Loads the wasm and generates the Spiral keys. Call early; retrieve() awaits it. */
  warm(): Promise<void> {
    if (!this.initPromise) {
      this.initPromise = this.call({ type: 'init' }).then((t) => {
        this.timings.wasmLoadMs = t.wasmLoadMs;
        this.timings.keygenMs = t.keygenMs;
        this.timings.wasm = t.wasm ?? null;
        this.timings.wasmStart = t.wasmStart;
        this.timings.keygenStart = t.keygenStart;
        console.log(`[pirsona] PIR client ready (wasm ${t.wasmLoadMs}ms, keygen ${t.keygenMs}ms)`);
      });
      this.initPromise.catch(() => { this.initPromise = null; });
    }
    return this.initPromise;
  }

  /**
   * Generates the keys and uploads the public parameters ahead of round 1. Call it the moment a
   * presence check looks likely (the visitor's first touch of the widget): the upload then overlaps
   * the passkey prompt instead of following it. retrieve() waits for it and falls back to sending
   * the parameters inline when it failed.
   */
  upload(): Promise<void> {
    if (!this.uploadPromise) {
      this.uploadPromise = (async () => {
        await this.warm();
        const t0 = performance.now();
        const body: Uint8Array = await this.call({ type: 'paramsRequest' });
        let r: PirResponse;
        try {
          r = await this.post('/v1/pir/params', body);
        } catch (e) {
          // No HTTP answer (network, timeout, relay): still a pir_params row, with status 0.
          const ms = Math.round(performance.now() - t0);
          this.timings.params = { start: t0, postStart: t0, ms, fetchMs: ms, uploadMs: null, up: body.length, down: 0, status: 0, serverTiming: null };
          throw e;
        }
        this.timings.params = this.round(t0, body.length, r);
        if (r.status !== 204 && r.status !== 200) await this.fail('params', r.status, r.bytes);
        console.log(`[pirsona] PIR parameters uploaded ahead of time (${(body.length / 1e6).toFixed(1)} MB, ${this.timings.params.ms}ms)`);
      })();
      this.uploadPromise.catch((e) => console.warn('[pirsona] early PIR parameter upload failed; round 1 will carry them:', e));
    }
    return this.uploadPromise;
  }

  private async post(path: string, body: Uint8Array): Promise<PirResponse> {
    const ctrl = new AbortController();
    const timer = setTimeout(() => ctrl.abort(), REQUEST_TIMEOUT_MS);
    const t0 = performance.now();
    try {
      const headers = { 'Content-Type': 'application/octet-stream' };
      if (this.cfg.url) {
        const res = await timedPost(this.cfg.url.replace(/\/+$/, '') + path, body, { headers, signal: ctrl.signal });
        return { status: res.status, bytes: res.bytes, fetchMs: res.totalMs, uploadMs: res.uploadMs, serverTiming: res.header('server-timing'), postStart: t0 };
      }
      // Relay mode: fetch is wrapped (core/ohttp.ts), and the relay's upload is the one that counts.
      const res = await fetch(path, { method: 'POST', headers, body: body as BodyInit, signal: ctrl.signal });
      const bytes = new Uint8Array(await res.arrayBuffer());
      const uploadMs = (res as Response & { relayTiming?: RelayTiming }).relayTiming?.uploadMs ?? null;
      return { status: res.status, bytes, fetchMs: Math.round(performance.now() - t0), uploadMs, serverTiming: res.headers.get('server-timing'), postStart: t0 };
    } finally {
      clearTimeout(timer);
    }
  }

  private round(t0: number, up: number, r: PirResponse): PirRoundTiming {
    return { start: t0, postStart: r.postStart, ms: Math.round(performance.now() - t0), fetchMs: r.fetchMs, uploadMs: r.uploadMs, up, down: r.bytes.length, status: r.status, serverTiming: r.serverTiming };
  }

  private async fail(path: string, status: number, bytes: Uint8Array): Promise<never> {
    const msg = await this.call({ type: 'errorMessage', bytes }).catch(() => null);
    throw new Error(`PIR ${path} failed: HTTP ${status}${msg ? ` (${msg})` : ''}`);
  }

  /**
   * Runs both rounds. `signedMessage` is `authenticatorData || SHA-256(clientDataJSON)` and
   * `signature` the assertion signature: they pick the right key when fingerprints collide.
   */
  async retrieve(
    input: { credentialId: Uint8Array; signedMessage: Uint8Array; signature: Uint8Array },
    onProgress?: (status: string) => void,
    /** Called with the public key as soon as round 1 has it, before round 2 (the signature proof can start). */
    onKey?: (key: { pubKeyX: Uint8Array; pubKeyY: Uint8Array; leafIndex: number }) => void,
  ): Promise<PirKeyData> {
    await this.warm();
    onProgress?.('Looking up your key privately');
    // Parameters already on their way (upload()): wait for them, and send round 1 without them.
    let uploaded = false;
    this.timings.uploadBytes = 0;
    if (this.uploadPromise) {
      const tw = performance.now();
      uploaded = await this.uploadPromise.then(() => true, () => false);
      this.timings.paramsWaitMs = Math.round(performance.now() - tw);
      // A failed upload still sent its bytes (usually all of them): count them too.
      if (this.timings.params) this.timings.uploadBytes += this.timings.params.up;
    }
    const t0 = performance.now();
    let req1: Uint8Array = await this.call({ type: 'lookupRequest', credentialId: input.credentialId, includePubParams: !uploaded });
    let r1 = await this.post('/v1/pir/lookup', req1);
    let resentLookup = false;
    if (r1.status === 410 && uploaded) {
      // The service lost the early upload (restart, eviction, TTL): round 1 carries the parameters.
      req1 = await this.call({ type: 'lookupRequest', credentialId: input.credentialId, includePubParams: true });
      r1 = await this.post('/v1/pir/lookup', req1);
      resentLookup = true;
    }
    this.timings.uploadBytes += req1.length;
    this.timings.lookup = this.round(t0, req1.length, r1);
    if (resentLookup) (this.timings.lookup as any).resentParams = true;
    else if (uploaded) (this.timings.lookup as any).paramsAhead = true;
    if (r1.status !== 200) await this.fail('lookup', r1.status, r1.bytes);
    const found = await this.call({ type: 'finishLookup', response: r1.bytes, signedMessage: input.signedMessage, signature: input.signature }, [r1.bytes.buffer]);
    this.timings.lookupMs = Math.round(performance.now() - t0);
    this.timings.lookup.ms = this.timings.lookupMs;

    onKey?.({ pubKeyX: found.x, pubKeyY: found.y, leafIndex: found.leafIndex });
    onProgress?.('Fetching your inclusion path');
    const t1 = performance.now();
    let req2: Uint8Array = await this.call({ type: 'pathRequest', leafIndex: found.leafIndex, includePubParams: false });
    let r2 = await this.post('/v1/pir/path', req2);
    let resent = false;
    if (r2.status === 410) {
      // The service already dropped our parameters (restart, eviction, or a retry): send them again.
      req2 = await this.call({ type: 'pathRequest', leafIndex: found.leafIndex, includePubParams: true });
      this.timings.uploadBytes! += req2.length;
      r2 = await this.post('/v1/pir/path', req2);
      resent = true;
    } else {
      this.timings.uploadBytes! += req2.length;
    }
    this.timings.path = this.round(t1, req2.length, r2);
    if (resent) (this.timings.path as any).resentParams = true;
    if (r2.status !== 200) await this.fail('path', r2.status, r2.bytes);
    const path = await this.call({ type: 'finishPath', response: r2.bytes }, [r2.bytes.buffer]);
    this.timings.pathMs = Math.round(performance.now() - t1);
    this.timings.path.ms = this.timings.pathMs;
    this.timings.decodeMs = (found.decodeMs || 0) + (path.decodeMs || 0);
    this.timings.decodes = [
      { round: 'lookup', start: found.decodeStart, ms: found.decodeMs || 0 },
      { round: 'path', start: path.decodeStart, ms: path.decodeMs || 0 },
    ];
    this.timings.candidates = found.candidates;
    console.log(`[pirsona] PIR retrieval: lookup ${this.timings.lookupMs}ms (${found.candidates} candidate${found.candidates === 1 ? '' : 's'}), path ${this.timings.pathMs}ms, uploaded ${(this.timings.uploadBytes! / 1e6).toFixed(1)} MB`);
    return {
      pubKeyX: found.x,
      pubKeyY: found.y,
      merkleRoot: path.root,
      merklePath: path.pathElements,
      merklePathIndices: path.pathIndices,
      leafIndex: found.leafIndex,
      epoch: path.epoch,
    };
  }

  /** Ends the worker. A new presence check needs a new retriever (fresh keys = unlinkable). */
  dispose(): void {
    this.worker?.terminate();
    this.worker = null;
    this.initPromise = null;
    this.uploadPromise = null;
  }
}
