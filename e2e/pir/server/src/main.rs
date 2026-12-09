use pir_server::state::{AppState, Settings};
use std::net::SocketAddr;
use tracing::info;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[tokio::main]
async fn main() {
  tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,tower_http=info".into())).init();
  let settings = Settings::from_env().unwrap_or_else(|e| {
    eprintln!("configuration error: {e}");
    std::process::exit(2);
  });
  let bind: SocketAddr = settings.bind.parse().unwrap_or_else(|e| {
    eprintln!("PIR_BIND {:?}: {e}", settings.bind);
    std::process::exit(2);
  });
  info!(height = settings.height, threads = settings.threads, synthetic_fill = ?settings.synthetic_fill, synthetic_seed = settings.synthetic_seed, avx2_compiled = cfg!(target_feature = "avx2"), avx2_cpu = cpu_has_avx2(), "starting pir-server");
  if cfg!(target_arch = "x86_64") && !cfg!(target_feature = "avx2") {
    tracing::warn!("built without AVX2: spiral-rs runs its scalar NTT (see pir/.cargo/config.toml)");
  }
  let state = AppState::new(settings).expect("state");
  {
    let c = state.cfg;
    info!(
      n = c.n(),
      nu_1 = c.spiral.db_dim_1,
      nu_2 = c.spiral.db_dim_2,
      item_bytes = c.item_bytes(),
      query_bytes = c.query_bytes(),
      setup_bytes = c.setup_bytes(),
      response_bytes = c.response_bytes(),
      table_size = c.cuckoo.table_size,
      bucket_size = c.cuckoo.bucket_size,
      stash_size = c.cuckoo.stash_size,
      fingerprint_bits = c.cuckoo.fingerprint_bits,
      spiral_gib = format!("{:.1}", c.spiral_bytes() as f64 / (1u64 << 30) as f64),
      "parameters"
    );
  }
  state.spawn_cache_sweeper();
  state.spawn_initial_fill();
  let listener = tokio::net::TcpListener::bind(bind).await.expect("bind");
  info!(%bind, "listening");
  axum::serve(listener, pir_server::app(state)).with_graceful_shutdown(shutdown()).await.expect("serve");
}

fn cpu_has_avx2() -> bool {
  #[cfg(target_arch = "x86_64")]
  {
    std::arch::is_x86_feature_detected!("avx2")
  }
  #[cfg(not(target_arch = "x86_64"))]
  {
    false
  }
}

async fn shutdown() {
  let _ = tokio::signal::ctrl_c().await;
  info!("shutting down");
}
