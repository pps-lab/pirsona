use crate::cache::PubParamsCache;
use parking_lot::{Mutex, RwLock};
use pop_pir::config::PirConfig;
use pop_pir::database::PirDatabase;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

#[derive(Debug, Clone)]
pub struct Settings {
  pub height: u8,
  pub bind: String,
  pub admin_token: String,
  pub cache_max: usize,
  pub cache_ttl: Duration,
  pub max_concurrent_queries: usize,
  pub queue_timeout: Duration,
  pub threads: usize,
}

fn env_or<T: std::str::FromStr>(name: &str, default: T) -> Result<T, String> {
  match std::env::var(name) {
    Ok(v) => v.parse().map_err(|_| format!("{name}={v:?} is not valid")),
    Err(_) => Ok(default),
  }
}

impl Settings {
  pub fn from_env() -> Result<Self, String> {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
    let admin_token = std::env::var("PIR_ADMIN_TOKEN").map_err(|_| "PIR_ADMIN_TOKEN must be set".to_string())?;
    if admin_token.len() < 16 {
      return Err("PIR_ADMIN_TOKEN must be at least 16 characters".into());
    }
    Ok(Settings {
      height: env_or("PIR_HEIGHT", pop_pir::PROD_HEIGHT)?,
      bind: env_or("PIR_BIND", "0.0.0.0:8080".to_string())?,
      admin_token,
      cache_max: env_or("PIR_PUBPARAMS_CACHE_MAX", 32usize)?,
      cache_ttl: Duration::from_secs(env_or("PIR_PUBPARAMS_TTL_SECS", 600u64)?),
      max_concurrent_queries: env_or("PIR_MAX_CONCURRENT_QUERIES", cores)?,
      queue_timeout: Duration::from_millis(env_or("PIR_QUEUE_TIMEOUT_MS", 10_000u64)?),
      threads: env_or("PIR_THREADS", cores)?,
    })
  }

  /// Settings for tests: the test height, a fixed token, small cache.
  pub fn for_tests(height: u8) -> Self {
    Settings {
      height,
      bind: "127.0.0.1:0".into(),
      admin_token: "test-token-test-token".into(),
      cache_max: 4,
      cache_ttl: Duration::from_secs(60),
      max_concurrent_queries: 2,
      queue_timeout: Duration::from_secs(5),
      threads: 2,
    }
  }
}

#[derive(Clone)]
pub struct AppState {
  pub cfg: &'static PirConfig,
  pub settings: Arc<Settings>,
  /// `None` until the first snapshot has been installed.
  pub db: Arc<RwLock<Option<PirDatabase>>>,
  pub cache: Arc<Mutex<PubParamsCache>>,
  pub queries: Arc<Semaphore>,
  pub pool: Arc<rayon::ThreadPool>,
  pub started: Instant,
}

impl AppState {
  pub fn new(settings: Settings) -> Result<Self, String> {
    let cfg = PirConfig::for_height(settings.height).map_err(|e| e.to_string())?;
    cfg.validate()?;
    let pool = rayon::ThreadPoolBuilder::new().num_threads(settings.threads).thread_name(|i| format!("pir-{i}")).build().map_err(|e| e.to_string())?;
    Ok(AppState {
      cfg,
      db: Arc::new(RwLock::new(None)),
      cache: Arc::new(Mutex::new(PubParamsCache::new(settings.cache_max, settings.cache_ttl))),
      queries: Arc::new(Semaphore::new(settings.max_concurrent_queries.max(1))),
      pool: Arc::new(pool),
      settings: Arc::new(settings),
      started: Instant::now(),
    })
  }

  pub fn spawn_cache_sweeper(&self) {
    let cache = self.cache.clone();
    tokio::spawn(async move {
      let mut tick = tokio::time::interval(Duration::from_secs(60));
      loop {
        tick.tick().await;
        let swept = cache.lock().sweep(Instant::now());
        if swept > 0 {
          tracing::info!(swept, "expired public parameters");
        }
      }
    });
  }
}
