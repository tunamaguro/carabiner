use axum::{Router, ServiceExt, routing};

#[tokio::main]
async fn main() {
    tracing_init();

    let router: Router<()> = Router::new()
        .route("/", routing::get(async || "hello world"))
        .layer(tower_http::trace::TraceLayer::new_for_http());

    let app = tower::ServiceBuilder::new()
        .layer(tower_http::normalize_path::NormalizePathLayer::trim_trailing_slash())
        .service(router.into_service::<axum::body::Body>())
        .into_make_service();

    let listener = tokio::net::TcpListener::bind("0.0.0.0:3000").await.unwrap();
    axum::serve(listener, app).with_graceful_shutdown(shutdown_signal()).await.unwrap();
}

async fn shutdown_signal() {
    use tokio::signal;
    let ctrl_c = async {
        signal::ctrl_c().await.expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("failed to install signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

fn tracing_init() {
    use tracing_subscriber::layer::{Layer, SubscriberExt};
    use tracing_subscriber::util::SubscriberInitExt;

    /// Filters out span context for event logging
    pub struct NoSpanContextFilter;

    impl<S> tracing_subscriber::layer::Filter<S> for NoSpanContextFilter
    where
        S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
    {
        fn enabled(
            &self,
            metadata: &tracing::Metadata<'_>,
            _cx: &tracing_subscriber::layer::Context<'_, S>,
        ) -> bool {
            !metadata.is_span()
        }
    }

    let fmt_layer = tracing_subscriber::fmt::Layer::default()
        .compact()
        .with_span_events(tracing_subscriber::fmt::format::FmtSpan::NONE)
        .with_ansi(true)
        .with_level(true)
        .with_target(true)
        .with_file(true)
        .with_line_number(true);

    let subscriber = tracing_subscriber::Registry::default()
        .with(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            format!("{}=debug,tower_http=debug,axum::rejection=trace", env!("CARGO_CRATE_NAME"))
                .into()
        }))
        .with(fmt_layer.with_filter(NoSpanContextFilter));
    subscriber.init();
}
