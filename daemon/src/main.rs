//! kick-daemon: static ARMv7 replacement for the com.tvcontrol.kick Node 8 service.
mod companion;
mod config;
mod cors;
mod follows;
mod img;
mod kick;
mod oauth;
#[cfg(test)]
mod phase2_tests;
mod http;
mod rpc;
mod state;
mod store;
mod util;

use config::{Cli, Config, VERSION};
use state::AppState;
use std::future::IntoFuture;
use std::net::SocketAddr;
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cfg = match config::parse(args, |k| std::env::var(k).ok()) {
        Ok(Cli::Run(c)) => c,
        Ok(Cli::Help) => {
            println!("{}", config::USAGE);
            return;
        }
        Ok(Cli::Version) => {
            println!("kick-daemon {VERSION}");
            return;
        }
        Err(e) => {
            eprintln!("kick-daemon: {e}\n\n{}", config::USAGE);
            std::process::exit(2);
        }
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(4)
        .build()
        .expect("tokio runtime");
    let code = rt.block_on(run(cfg));
    drop(rt);
    std::process::exit(code);
}

async fn wait_for_signal(state: std::sync::Arc<AppState>) {
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
    let mut int = signal(SignalKind::interrupt()).expect("SIGINT handler");
    // Ignore SIGHUP so a daemon started from a telnet/ssh session survives the session closing.
    if let Ok(mut hup) = signal(SignalKind::hangup()) {
        let st = state.clone();
        tokio::spawn(async move {
            while hup.recv().await.is_some() {
                st.log("SIGHUP ignored");
            }
        });
    }
    let name = tokio::select! {
        _ = term.recv() => "SIGTERM",
        _ = int.recv() => "SIGINT",
    };
    state.log(format!("{name} received, shutting down"));
}

async fn run(cfg: Config) -> i32 {
    let (data, report) = store::load(&cfg.data);
    let state = AppState::new(cfg.clone(), data);
    state.log(format!("kick-daemon {VERSION} starting; data {} ({report})", cfg.data.display()));
    let listener = match tokio::net::TcpListener::bind(cfg.bind).await {
        Ok(l) => l,
        Err(e) => {
            state.log(format!("cannot bind {}: {e}", cfg.bind));
            return 1;
        }
    };
    state.log(format!("listening on {}", cfg.bind));
    let saver = tokio::spawn(state.clone().saver());
    let app = http::router(state.clone());
    let sig_state = state.clone();
    let server = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async move {
            wait_for_signal(sig_state.clone()).await;
            sig_state.request_shutdown();
        })
        .into_future();
    tokio::pin!(server);
    let mut sd = state.shutdown_tx.subscribe();
    let mut code = 0;
    tokio::select! {
        r = &mut server => if let Err(e) = r { state.log(format!("server error: {e}")); code = 1; },
        _ = async { let _ = sd.wait_for(|v| *v).await; tokio::time::sleep(Duration::from_secs(3)).await; } => {
            state.log("graceful shutdown timed out after 3 s; dropping remaining connections");
        }
    }
    state.request_shutdown();
    let _ = tokio::time::timeout(Duration::from_secs(2), saver).await;
    match state.flush() {
        Ok(true) => state.log("final save written"),
        Ok(false) => {}
        Err(_) => code = 1,
    }
    state.log("stopped");
    code
}
