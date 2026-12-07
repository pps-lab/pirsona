//! Error type shared by the client, the database and the wire codec.

#[derive(Debug, thiserror::Error)]
pub enum PirError {
  #[error("unsupported tree height {0}")]
  Config(u8),
  #[error("malformed message: {0}")]
  Wire(&'static str),
  #[error("height mismatch: message is for height {got}, this side runs height {want}")]
  HeightMismatch { got: u8, want: u8 },
  #[error("leaf index {0} is outside the tree")]
  IndexOutOfRange(u32),
  #[error("cuckoo table and stash are full")]
  CuckooFull,
  #[error("invalid public key")]
  InvalidKey,
  #[error("no retrieved key verifies the signature")]
  NoCandidate,
  #[error("client state error: {0}")]
  State(&'static str),
}
