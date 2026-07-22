use anyhow::Result;

#[tokio::main]
async fn main() -> Result<()> {
    rird::cli::run_cli().await
}
