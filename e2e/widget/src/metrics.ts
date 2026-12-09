/**
 * Client-side latency instrumentation. Every page in a verification flow (the widget iframe, the
 * host-page SDK, the phone page) keeps one FlowMetrics: it records marks and timed spans relative to
 * the script's start and posts them in batches to POST /widget/:id/metrics, where metrics.js stores
 * them next to the server's own request timings (same session id, so the halves can be joined).
 *
 * Events carry a sequence number and a per-page run id; the server drops a duplicate, so a batch may
 * be sent twice (a keepalive fetch at the end of the flow and a beacon on pagehide).
 */

export type MetricsSource = 'web-widget' | 'web-sdk' | 'web-mobile';

export interface MetricEvent {
  seq: number;
  flow?: string | null;
  event: string;
  /** ms since the script started: when a timed event (one with a duration) began, else when it happened */
  t: number;
  duration?: number;
  bytesUp?: number;
  bytesDown?: number;
  ok?: boolean;
  meta?: Record<string, unknown>;
}

export type EventFields = Omit<Partial<MetricEvent>, 'seq' | 'event' | 't'>;

/** mark() fields: `start` is when a timed event began, as a performance.now() value of this page. */
export type MarkFields = EventFields & { start?: number };

/**
 * Timing contract version, sent in the context. 2: `t` is the start of every event with a duration
 * (spans, and marks that pass `start` or are recorded the moment they end). Before that, a mark with
 * a duration carried the time it was recorded, which for the stages reported after the fact (PIR
 * rounds, prover setup) was neither their start nor their end. metrics.js reads both.
 */
export const TIMING_VERSION = 2;

/** A wall-clock time (ms since the epoch, e.g. a worker's `performance.timeOrigin + now()`) as a
 * performance.now() value of this page, for mark()'s `start`. */
export function fromEpoch(epochMs: number): number {
  return epochMs - performance.timeOrigin;
}

const MAX_BATCH = 250;

function randomId(): string {
  const bytes = new Uint8Array(6);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, b => b.toString(16).padStart(2, '0')).join('');
}

/** What the environment looks like, sent once per page with the first batch. */
export function clientContext(extra: Record<string, unknown> = {}): Record<string, unknown> {
  const nav = navigator as any;
  const conn = nav.connection || nav.mozConnection || nav.webkitConnection;
  return {
    ua: navigator.userAgent,
    platform: nav.userAgentData?.platform || navigator.platform || null,
    mobile: nav.userAgentData?.mobile ?? null,
    cores: navigator.hardwareConcurrency ?? null,
    memoryGb: nav.deviceMemory ?? null,
    connection: conn ? { effectiveType: conn.effectiveType ?? null, rtt: conn.rtt ?? null, downlink: conn.downlink ?? null, saveData: conn.saveData ?? null } : null,
    crossOriginIsolated: (globalThis as any).crossOriginIsolated ?? null,
    viewport: { w: innerWidth, h: innerHeight },
    ...extra,
  };
}

/** Size of a fetch body in bytes, for the request side of a transfer. */
export function bodyBytes(body: BodyInit | null | undefined): number | undefined {
  if (body == null) return undefined;
  if (typeof body === 'string') return new TextEncoder().encode(body).length;
  if (body instanceof Blob) return body.size;
  if (body instanceof ArrayBuffer) return body.byteLength;
  if (ArrayBuffer.isView(body)) return body.byteLength;
  return undefined;
}

/** The document's resource timings for our own assets (bundles, workers, wasm), compact. */
export function resourceTimings(pattern = /\/(js|vega|pir|circuits)\/|-worker\.js/): Record<string, unknown>[] {
  try {
    return performance.getEntriesByType('resource')
      .filter(e => pattern.test(e.name))
      .slice(0, 40)
      .map(e => {
        const r = e as PerformanceResourceTiming;
        let path = r.name;
        try { path = new URL(r.name).pathname; } catch { /* keep */ }
        return {
          path,
          start: Math.round(r.startTime),
          duration: Math.round(r.duration),
          transfer: r.transferSize || null,
          body: r.encodedBodySize || null,
          cached: r.transferSize === 0 && r.encodedBodySize > 0,
        };
      });
  } catch {
    return [];
  }
}

export interface FlowMetricsOptions {
  source: MetricsSource;
  /** API base with a trailing slash ('' for same-origin). The endpoint is `${apiBase}widget/<id>/metrics`. */
  apiBase?: string;
  sessionId?: string | null;
  context?: Record<string, unknown>;
}

export class FlowMetrics {
  readonly run = randomId();
  readonly source: MetricsSource;
  flow: string | null = null;
  private apiBase: string;
  private sessionId: string | null;
  private context: Record<string, unknown> | null;
  private events: MetricEvent[] = [];
  private seq = 0;
  private sent = 0;
  private readonly origin = performance.now();
  private flowStart: number | null = null;
  private inflight: Promise<void> | null = null;
  /** Called by end(), before the flush (the end-to-end benchmark reads the rows from here). */
  onEnd: ((ok: boolean, meta: Record<string, unknown>) => void) | null = null;

  constructor(opts: FlowMetricsOptions) {
    this.source = opts.source;
    this.apiBase = opts.apiBase || '';
    this.sessionId = opts.sessionId || null;
    // Always sent with the first batch: how to read `t`, and the wall clock at t = 0 (device clock;
    // the dashboard prefers aligning on the server's request timings).
    this.context = { ...(opts.context || {}), tv: TIMING_VERSION, epochMs: Math.round(performance.timeOrigin + this.origin) };
    // Whatever is still buffered goes out when the page is hidden or unloaded.
    const onHide = () => { this.flush(true); };
    addEventListener('pagehide', onHide);
    document.addEventListener('visibilitychange', () => { if (document.hidden) onHide(); });
  }

  /** Late-bound: the SDK only knows the session once it has created it. */
  attach(sessionId: string): void {
    this.sessionId = sessionId;
  }

  /** Wall-clock ms (since the epoch) at t = 0, to place this page's rows on another page's clock. */
  get startEpoch(): number {
    return performance.timeOrigin + this.origin;
  }

  /** ms since the script started */
  now(): number {
    return Math.round((performance.now() - this.origin) * 10) / 10;
  }

  /** Starts a flow: later `end()` durations count from here (the user's first action, typically). */
  begin(flow: string, event?: string, fields?: EventFields): void {
    this.flow = flow;
    this.flowStart = performance.now();
    if (event) this.mark(event, fields);
  }

  /**
   * A moment, or a timed event that is already over. With a `duration`, `t` is its start: `start`
   * when given, else now − duration (it ended just now). Pass `start` for stages reported after the
   * fact, or they land in the wrong place on the timeline.
   */
  mark(event: string, fields: MarkFields = {}): void {
    const { start, ...rest } = fields;
    let t = this.now();
    if (start != null && Number.isFinite(start)) t = Math.round((start - this.origin) * 10) / 10;
    else if (rest.duration != null && Number.isFinite(rest.duration)) t = Math.round((t - rest.duration) * 10) / 10;
    const e: MetricEvent = { seq: this.seq++, event, t, ...rest };
    if (e.flow === undefined) e.flow = this.flow;
    if (e.duration != null) e.duration = Math.round(e.duration * 10) / 10;
    this.events.push(e);
  }

  /** A timed span: call the returned function when it ends. */
  span(event: string, fields: EventFields = {}): (more?: EventFields) => void {
    const t0 = performance.now();
    const tRel = this.now();
    let done = false;
    return (more: EventFields = {}) => {
      if (done) return;
      done = true;
      const e: MetricEvent = { seq: this.seq++, event, t: tRel, duration: Math.round((performance.now() - t0) * 10) / 10, ...fields, ...more };
      if (e.flow === undefined) e.flow = this.flow;
      this.events.push(e);
    };
  }

  /** fetch() with the transfer recorded: duration, request / response bytes, status. */
  async timeFetch(event: string, input: string, init: RequestInit = {}, fields: EventFields = {}): Promise<Response> {
    let path = input;
    try { path = new URL(input, location.href).pathname; } catch { /* keep */ }
    path = path.replace(/^\/widget\/[0-9a-f]{32}(?=\/|$)/, '/widget/:id'); // rows carry no ids
    const end = this.span(event, { bytesUp: bodyBytes(init.body), ...fields });
    try {
      const res = await fetch(input, init);
      const len = Number(res.headers.get('content-length'));
      end({ ok: res.ok, bytesDown: Number.isFinite(len) && len > 0 ? len : undefined, meta: { path, status: res.status, serverTiming: res.headers.get('server-timing'), ...(fields.meta || {}) } });
      return res;
    } catch (e: any) {
      end({ ok: false, meta: { path, error: String(e && e.message || e).slice(0, 200), ...(fields.meta || {}) } });
      throw e;
    }
  }

  /** Ends the current flow (one 'flow_end' row with the time since begin()) and flushes. */
  end(ok: boolean, meta: Record<string, unknown> = {}): void {
    const duration = this.flowStart == null ? this.now() : Math.round((performance.now() - this.flowStart) * 10) / 10;
    this.mark('flow_end', { ok, duration, meta });
    this.flowStart = null;
    try { this.onEnd?.(ok, meta); } catch { /* never break the flow */ }
    this.flush();
  }

  /** Every row recorded so far, sent or not. */
  snapshot(): MetricEvent[] {
    return this.events.map(e => ({ ...e }));
  }

  /** Resolves once the upload in flight, if any, is over. */
  idle(): Promise<void> {
    return this.inflight || Promise.resolve();
  }

  /** Sends what has not been sent yet. With `beacon`, uses sendBeacon (page is going away). */
  flush(beacon = false): Promise<void> {
    if (!this.sessionId || this.sent >= this.events.length) return Promise.resolve();
    const batch = this.events.slice(this.sent, this.sent + MAX_BATCH);
    const from = this.sent;
    this.sent += batch.length;
    const body = JSON.stringify({
      source: this.source,
      run: this.run,
      context: from === 0 ? this.context : undefined,
      events: batch,
    });
    const url = `${this.apiBase}widget/${encodeURIComponent(this.sessionId)}/metrics`;
    // text/plain keeps it a simple request: no preflight for the cross-origin SDK, and sendBeacon
    // only sends simple content types without one.
    if (beacon && navigator.sendBeacon) {
      try {
        if (navigator.sendBeacon(url, new Blob([body], { type: 'text/plain' }))) return Promise.resolve();
      } catch { /* fall through to fetch */ }
    }
    const p = fetch(url, { method: 'POST', headers: { 'Content-Type': 'text/plain' }, body, keepalive: true, mode: 'cors', credentials: 'omit' })
      .then(res => { if (!res.ok) throw new Error(`HTTP ${res.status}`); })
      .catch(() => { this.sent = Math.min(this.sent, from); }) // retried by the next flush; dedup is server-side
      .then(() => { if (this.inflight === p) this.inflight = null; });
    this.inflight = p;
    return p;
  }
}
