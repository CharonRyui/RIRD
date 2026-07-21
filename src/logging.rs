use std::io::stdout;

use tracing_appender::non_blocking::WorkerGuard;

pub fn init_tracing() -> WorkerGuard {
    let (non_blocking, guard) = tracing_appender::non_blocking(stdout());

    tracing_subscriber::fmt().with_writer(non_blocking).init();
    tracing::info!("tracing console appender initialized");
    guard
}
