// fetch() can't say when a request body finished sending, so large uploads go through XHR, whose upload
// events can. The split shows whether slow PIR rounds are the visitor's uplink or the server.
export interface TimedResponse {
  status: number;
  bytes: Uint8Array;
  header(name: string): string | null;
  uploadMs: number;
  /** Upload finished to first response byte: the server, plus any relay. */
  waitMs: number;
  downloadMs: number;
  totalMs: number;
}

export function timedPost(url: string, body: Uint8Array, options: { headers?: Record<string, string>; signal?: AbortSignal | null } = {}): Promise<TimedResponse> {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open('POST', url);
    xhr.responseType = 'arraybuffer';
    for (const [name, value] of Object.entries(options.headers || {})) xhr.setRequestHeader(name, value);

    const start = performance.now();
    let uploaded: number | null = null;
    let firstByte: number | null = null;
    xhr.upload.onload = () => { uploaded = performance.now(); };
    xhr.onreadystatechange = () => {
      if (xhr.readyState === XMLHttpRequest.HEADERS_RECEIVED && firstByte === null) firstByte = performance.now();
    };
    xhr.onload = () => {
      const end = performance.now();
      const responded = firstByte ?? end;
      const sent = uploaded ?? responded;
      resolve({
        status: xhr.status,
        bytes: new Uint8Array(xhr.response as ArrayBuffer),
        header: (name) => xhr.getResponseHeader(name),
        uploadMs: Math.round(sent - start),
        waitMs: Math.round(responded - sent),
        downloadMs: Math.round(end - responded),
        totalMs: Math.round(end - start),
      });
    };
    xhr.onerror = () => reject(new TypeError('Network request failed'));
    xhr.onabort = () => reject(new DOMException('The request was aborted', 'AbortError'));

    if (options.signal?.aborted) return xhr.abort();
    options.signal?.addEventListener('abort', () => xhr.abort(), { once: true });
    xhr.send(body as XMLHttpRequestBodyInit);
  });
}
