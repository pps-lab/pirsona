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
  info!(height = settings.height, threads = settings.threads, avx2_compiled = cfg!(target_feature = "avx2"), avx2_cpu = cpu_has_avx2(), "starting pir-server");
  if cfg!(target_arch = "x86_64") && !cfg!(target_feature = "avx2") {
    tracing::warn!("built without AVX2: spiral-rs runs its scalar NTT (see pir/.cargo/config.toml)");
  }
  let state = AppState::new(settings).expect("state");
  state.spawn_cache_sweeper();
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
