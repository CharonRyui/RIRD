use std::io::stdout;

pub fn init_tracing() {
    let (non_blocking, _guard) = tracing_appender::non_blocking(stdout());

    tracing_subscriber::fmt().with_writer(non_blocking).init();
    tracing::info!("tracing console appender initialized");
}
