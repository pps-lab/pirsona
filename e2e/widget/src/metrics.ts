/**
 * Client-side latency instrumentation: the widget keeps one FlowMetrics, which records marks and
 * timed spans relative to the script's start. The benchmark page reads them when a presence check
 * ends (onEnd, snapshot) and derives every stage's time from them.
 */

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

/** A wall-clock time (ms since the epoch, e.g. a worker's `performance.timeOrigin + now()`) as a
 * performance.now() value of this page, for mark()'s `start`. */
export function fromEpoch(epochMs: number): number {
  return epochMs - performance.timeOrigin;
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

export class FlowMetrics {
  flow: string | null = null;
  private events: MetricEvent[] = [];
  private seq = 0;
  private readonly origin = performance.now();
  private flowStart: number | null = null;
  /** Called by end() (the end-to-end benchmark reads the rows from here). */
  onEnd: ((ok: boolean, meta: Record<string, unknown>) => void) | null = null;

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

  /** Ends the current flow: one 'flow_end' row with the time since begin(). */
  end(ok: boolean, meta: Record<string, unknown> = {}): void {
    const duration = this.flowStart == null ? this.now() : Math.round((performance.now() - this.flowStart) * 10) / 10;
    this.mark('flow_end', { ok, duration, meta });
    this.flowStart = null;
    try { this.onEnd?.(ok, meta); } catch { /* never break the flow */ }
  }

  /** Every row recorded so far. */
  snapshot(): MetricEvent[] {
    return this.events.map(e => ({ ...e }));
  }
}
