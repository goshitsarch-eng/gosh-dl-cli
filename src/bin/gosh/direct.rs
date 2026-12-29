//! Direct download mode - aria2-style CLI usage
//!
//! `gosh URL [URL2 URL3...]` downloads files right away with progress bars,
//! without entering the TUI. It is `gosh add --wait` without the result list.

use anyhow::Result;

use crate::app::App;
use crate::cli::AddArgs;
use crate::commands::add;
use crate::config::CliConfig;

pub async fn execute(args: AddArgs, config: CliConfig) -> Result<i32> {
    // Validate everything before the storage is opened.
    let prepared = add::prepare(&args)?;
    let app = App::new(config).await?;
    let result = add::run(&app, prepared).await;
    if let Err(e) = app.shutdown().await {
        tracing::warn!("Engine shutdown error: {e:#}");
    }
    result.map(|(_, code)| code)
}
