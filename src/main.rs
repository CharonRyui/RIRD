use anyhow::Result;

#[tokio::main]
async fn main() -> Result<()> {
    let _guard = rird::logging::init_tracing();
    rird::cli::run_cli().await
}
