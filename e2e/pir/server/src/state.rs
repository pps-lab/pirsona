use crate::cache::PubParamsCache;
use crate::fill::{self, Registered};
use parking_lot::{Mutex, RwLock};
use pop_pir::config::PirConfig;
use pop_pir::database::PirDatabase;
use rayon::prelude::*;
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
  /// `PIR_FILL`: fill the tree with generated credentials up to this many leaves (`full` =
  /// 2^height), for measurements against a full credential set. Unset: only Node's credentials.
  pub fill: Option<u64>,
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
      fill: match std::env::var("PIR_FILL") {
        Ok(v) if v.trim().is_empty() || v == "0" => None,
        Ok(v) if v == "full" => Some(u64::MAX),
        Ok(v) => Some(v.parse().map_err(|_| format!("PIR_FILL={v:?} must be a leaf count or `full`"))?),
        Err(_) => None,
      },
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
      fill: None,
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
  /// Held while a database is built or a snapshot applied, so two builds never overlap (at
  /// height 28 one build is ~370 GB).
  pub build_lock: Arc<tokio::sync::Mutex<()>>,
  /// Wall time and resident memory of the last full build.
  pub last_build: Arc<Mutex<Option<BuildStats>>>,
  /// With `PIR_FILL`: Node's credentials on their own (see `fill`). Changed only while the
  /// database's write lock or the build lock is held. `None` without a fill.
  pub registered: Arc<Mutex<Option<Registered>>>,
}

#[derive(Debug, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildStats {
  pub build_ms: u64,
  pub entries: usize,
  /// Generated credentials among them (`PIR_FILL`).
  pub generated: usize,
  pub rss_bytes: Option<u64>,
  pub peak_rss_bytes: Option<u64>,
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
      started: Instant::now(),
      build_lock: Arc::new(tokio::sync::Mutex::new(())),
      last_build: Arc::new(Mutex::new(None)),
      registered: Arc::new(Mutex::new(settings.fill.map(|_| Registered::new(cfg.height)))),
      settings: Arc::new(settings),
    })
  }

  /// The number of leaves `PIR_FILL` fills up to, if set.
  pub fn fill_target(&self) -> Option<u32> {
    self.settings.fill.map(|t| t.min(self.cfg.leaves() as u64) as u32)
  }

  /// Root of Node's credentials alone and the fill target, with `PIR_FILL`.
  pub fn credential_root(&self) -> Option<(String, u32)> {
    let target = self.fill_target()?;
    self.registered.lock().as_ref().map(|r| (crate::routes::hex_root(&r.root()), target))
  }

  /// Builds a database from credential entries (and the generated ones of `PIR_FILL` on the
  /// leaves they leave free) on the rayon pool, logging time and memory. Call from a blocking
  /// thread.
  pub fn build_db(&self, entries: Vec<pop_pir::database::Entry>) -> Result<PirDatabase, pop_pir::PirError> {
    let t0 = Instant::now();
    let cfg = self.cfg;
    let given = entries.len();
    let db = match self.fill_target() {
      None => self.pool.install(|| PirDatabase::from_entries(cfg, entries))?,
      Some(target) => {
        let taken = entries.iter().map(|e| e.leaf_index).collect();
        self.pool.install(|| PirDatabase::from_par_entries(cfg, entries.into_par_iter().chain(fill::entries(target, &taken))))?
      }
    };
    let stats = BuildStats {
      build_ms: t0.elapsed().as_millis() as u64,
      entries: db.leaf_count(),
      generated: db.leaf_count().saturating_sub(given),
      rss_bytes: crate::mem::rss_bytes(),
      peak_rss_bytes: crate::mem::peak_rss_bytes(),
    };
    tracing::info!(
      height = cfg.height,
      n = cfg.n(),
      entries = stats.entries,
      generated = stats.generated,
      build_ms = stats.build_ms,
      rss_gib = crate::mem::gib(stats.rss_bytes),
      peak_rss_gib = crate::mem::gib(stats.peak_rss_bytes),
      stash = db.stash_len(),
      root = %crate::routes::hex_root(&db.root()),
      "database built"
    );
    *self.last_build.lock() = Some(stats);
    Ok(db)
  }

  /// With `PIR_FILL`: builds the filled database at start, before Node sends a snapshot, which
  /// then applies in place. The service reports ready once it is built.
  pub fn spawn_initial_fill(&self) {
    if self.settings.fill.is_none() {
      return;
    }
    let st = self.clone();
    tokio::spawn(async move {
      let _guard = st.build_lock.clone().lock_owned().await;
      if st.db.read().is_some() {
        return;
      }
      let st2 = st.clone();
      match tokio::task::spawn_blocking(move || st2.build_db(Vec::new())).await {
        Ok(Ok(db)) => *st.db.write() = Some(db),
        Ok(Err(e)) => tracing::error!("initial fill failed: {e}"),
        Err(e) => tracing::error!("initial fill panicked: {e}"),
      }
    });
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
