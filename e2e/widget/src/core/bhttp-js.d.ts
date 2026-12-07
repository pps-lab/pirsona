// bhttp-js ships types, but its package exports don't point TypeScript at them.
declare module 'bhttp-js' {
  export class BHttpEncoder {
    encodeRequest(request: Request): Promise<Uint8Array>;
  }
  export class BHttpDecoder {
    decodeResponse(response: ArrayBuffer | Uint8Array): Response;
  }
}
