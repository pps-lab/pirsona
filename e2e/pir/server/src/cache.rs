//! Public parameters uploaded ahead of or in round 1, kept for round 2 (~6.75 MB each at
//! height 20). Bounded by count, evicted least-recently-used, swept by TTL, consumed when
//! round 2 arrives.

use pop_pir::wire::ParamId;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct PubParamsCache {
  map: HashMap<ParamId, (Arc<Vec<u8>>, Instant)>,
  cap: usize,
  ttl: Duration,
  pub evictions: u64,
}

impl PubParamsCache {
  pub fn new(cap: usize, ttl: Duration) -> Self {
    PubParamsCache { map: HashMap::new(), cap: cap.max(1), ttl, evictions: 0 }
  }

  pub fn put(&mut self, id: ParamId, bytes: Arc<Vec<u8>>, now: Instant) {
    if !self.map.contains_key(&id) && self.map.len() >= self.cap {
      let oldest = self.map.iter().min_by_key(|(_, (_, t))| *t).map(|(k, _)| *k).unwrap();
      self.map.remove(&oldest);
      self.evictions += 1;
    }
    self.map.insert(id, (bytes, now));
  }

  /// Round 1 without inline parameters: keeps the entry for round 2 and counts it as used now.
  pub fn get(&mut self, id: &ParamId, now: Instant) -> Option<Arc<Vec<u8>>> {
    let (bytes, t) = self.map.get_mut(id)?;
    *t = now;
    Some(bytes.clone())
  }

  pub fn take(&mut self, id: &ParamId) -> Option<Arc<Vec<u8>>> {
    self.map.remove(id).map(|(b, _)| b)
  }

  pub fn sweep(&mut self, now: Instant) -> usize {
    let before = self.map.len();
    let ttl = self.ttl;
    self.map.retain(|_, (_, t)| now.duration_since(*t) < ttl);
    before - self.map.len()
  }

  pub fn len(&self) -> usize {
    self.map.len()
  }

  pub fn is_empty(&self) -> bool {
    self.map.is_empty()
  }

  pub fn bytes(&self) -> usize {
    self.map.values().map(|(b, _)| b.len()).sum()
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn cap_and_ttl() {
    let mut c = PubParamsCache::new(2, Duration::from_secs(10));
    let t0 = Instant::now();
    c.put([1; 32], Arc::new(vec![0; 3]), t0);
    c.put([2; 32], Arc::new(vec![0; 3]), t0 + Duration::from_secs(1));
    c.put([3; 32], Arc::new(vec![0; 3]), t0 + Duration::from_secs(2));
    assert_eq!(c.len(), 2);
    assert_eq!(c.evictions, 1);
    assert!(c.take(&[1; 32]).is_none());
    assert!(c.get(&[9; 32], t0).is_none());
    assert!(c.get(&[2; 32], t0 + Duration::from_secs(5)).is_some());
    assert!(c.take(&[2; 32]).is_some());
    assert!(c.take(&[2; 32]).is_none());
    assert_eq!(c.sweep(t0 + Duration::from_secs(13)), 1);
    assert!(c.is_empty());
  }
}
