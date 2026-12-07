/**
 * Proof strategy interface — extensible for different proof types.
 *
 * Current: ZK proof of valid WebAuthn signature (proves knowledge of key)
 * Future:  ZK proof of merkle inclusion (proves key is in registered set)
 *          ZK proof with epoch nullifier (rate limiting)
 */

export interface WebAuthnCredential {
  credentialId: string;
  authenticatorData: Uint8Array;
  clientDataJSON: Uint8Array;
  signature: Uint8Array;
  challenge: Uint8Array;
  pubKeyX: Uint8Array;
  pubKeyY: Uint8Array;
  merkleRoot: string;
  merklePath: string[];
  merklePathIndices: number[];
}

export interface PirsonaProofResult {
  type: string;
  proof: Uint8Array;
  publicInputs: string[];
}

export interface ProofStrategy {
  type: string;
  /** Circuit version sent as `x-pirsona-circuit`; the server verifies under that circuit's key. */
  circuitVersion?: number;
  init(): Promise<void>;
  generateProof(credential: WebAuthnCredential): Promise<PirsonaProofResult>;
  destroy(): Promise<void>;
}
