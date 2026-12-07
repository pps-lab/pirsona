//! wasm-bindgen surface for the browser PIR client (`wasm-pack build --target web`, also built
//! for `nodejs` for tests). One `PirClient` per presence check.

use js_sys::{Array, Object, Reflect, Uint8Array};
use pop_pir::client::Client;
use pop_pir::wire;
use wasm_bindgen::prelude::*;

fn err(e: impl std::fmt::Display) -> JsError {
  JsError::new(&e.to_string())
}

fn set(obj: &Object, key: &str, val: impl Into<JsValue>) {
  Reflect::set(obj, &JsValue::from_str(key), &val.into()).expect("plain object");
}

fn hex(b: &[u8]) -> String {
  format!("0x{}", hex::encode(b))
}

#[wasm_bindgen(start)]
pub fn start() {
  console_error_panic_hook::set_once();
}

#[wasm_bindgen]
pub struct PirClient {
  inner: Client,
}

#[wasm_bindgen]
impl PirClient {
  /// Generates the Spiral keys for a tree height (slow: call it while the passkey prompt is open).
  #[wasm_bindgen(constructor)]
  pub fn new(height: u8) -> Result<PirClient, JsError> {
    Ok(PirClient { inner: Client::new(height).map_err(err)? })
  }

  pub fn height(&self) -> u8 {
    self.inner.height()
  }

  /// The public parameters alone (`POST /v1/pir/params`), to upload before the credential is known.
  #[wasm_bindgen(js_name = paramsRequest)]
  pub fn params_request(&self) -> Uint8Array {
    Uint8Array::from(self.inner.params_request().as_slice())
  }

  /// Round 1 body for the raw credential id bytes (`POST /v1/pir/lookup`). `include_pub_params`
  /// carries the parameters inline; `false` relies on an earlier `paramsRequest` (HTTP 410 when
  /// the service no longer has them).
  #[wasm_bindgen(js_name = lookupRequest)]
  pub fn lookup_request(&mut self, credential_id: &[u8], include_pub_params: bool) -> Uint8Array {
    Uint8Array::from(self.inner.lookup_request(credential_id, include_pub_params).as_slice())
  }

  /// Decodes the round 1 reply and picks the key that verifies the assertion. `signed_message`
  /// is `authenticatorData || SHA-256(clientDataJSON)`; `signature` DER or raw `r || s`.
  /// Returns `{ leafIndex, x: Uint8Array, y: Uint8Array, candidates }`.
  #[wasm_bindgen(js_name = finishLookup)]
  pub fn finish_lookup(&self, response: &[u8], signed_message: &[u8], signature: &[u8]) -> Result<Object, JsError> {
    let candidates = self.inner.finish_lookup(response).map_err(err)?;
    let chosen = Client::select_candidate(&candidates, signed_message, signature).map_err(err)?;
    let out = Object::new();
    set(&out, "leafIndex", chosen.leaf);
    set(&out, "x", Uint8Array::from(&chosen.x[..]));
    set(&out, "y", Uint8Array::from(&chosen.y[..]));
    set(&out, "candidates", candidates.len() as u32);
    Ok(out)
  }

  /// Round 2 body for a leaf (`POST /v1/pir/path`). `include_pub_params` re-sends the public
  /// parameters, for a retry after HTTP 410.
  #[wasm_bindgen(js_name = pathRequest)]
  pub fn path_request(&mut self, leaf_index: u32, include_pub_params: bool) -> Result<Uint8Array, JsError> {
    Ok(Uint8Array::from(self.inner.path_request(leaf_index, include_pub_params).map_err(err)?.as_slice()))
  }

  /// Decodes the round 2 reply: `{ pathElements: hex[], pathIndices: number[], root: hex, epoch }`,
  /// leaf to root, in the Vega prover's input shape.
  #[wasm_bindgen(js_name = finishPath)]
  pub fn finish_path(&self, response: &[u8]) -> Result<Object, JsError> {
    let path = self.inner.finish_path(response).map_err(err)?;
    let out = Object::new();
    set(&out, "pathElements", path.elements.iter().map(|e| JsValue::from_str(&hex(e))).collect::<Array>());
    set(&out, "pathIndices", path.indices.iter().map(|&i| JsValue::from_f64(i as f64)).collect::<Array>());
    set(&out, "root", hex(&path.root));
    set(&out, "epoch", path.epoch as f64);
    Ok(out)
  }
}

/// If `bytes` is a service error message, its text (`code: message`); otherwise null.
#[wasm_bindgen(js_name = errorMessage)]
pub fn error_message(bytes: &[u8]) -> Option<String> {
  wire::decode_error(bytes).map(|e| format!("{:?}: {}", e.code, e.message))
}
