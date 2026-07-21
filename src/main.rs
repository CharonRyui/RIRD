use anyhow::Result;

#[tokio::main]
async fn main() -> Result<()> {
    rird::logging::init_tracing();
    rird::cli::run_cli().await
}
