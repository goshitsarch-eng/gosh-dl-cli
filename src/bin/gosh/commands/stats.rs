use anyhow::Result;
use serde::Serialize;

use crate::app::App;
use crate::cli::OutputFormat;
use crate::format::format_speed;

#[derive(Serialize)]
struct GlobalStats {
    num_active: usize,
    num_waiting: usize,
    num_stopped: usize,
    download_speed: u64,
    upload_speed: u64,
    download_speed_formatted: String,
    upload_speed_formatted: String,
}

pub async fn execute(app: &App, output: OutputFormat) -> Result<()> {
    let stats = app.engine().global_stats();

    let formatted = GlobalStats {
        num_active: stats.num_active,
        num_waiting: stats.num_waiting,
        num_stopped: stats.num_stopped,
        download_speed: stats.download_speed,
        upload_speed: stats.upload_speed,
        download_speed_formatted: format!("{}/s", format_speed(stats.download_speed)),
        upload_speed_formatted: format!("{}/s", format_speed(stats.upload_speed)),
    };

    match output {
        OutputFormat::Json | OutputFormat::JsonPretty => crate::out::json(&formatted, output)?,
        OutputFormat::Table => {
            outln!("Global Statistics");
            outln!("=================");
            outln!();
            outln!("Downloads:");
            outln!("  Active:   {}", stats.num_active);
            outln!("  Waiting:  {}", stats.num_waiting);
            outln!("  Stopped:  {}", stats.num_stopped);
            outln!(
                "  Total:    {}",
                stats.num_active + stats.num_waiting + stats.num_stopped
            );
            outln!();
            outln!("Speed:");
            outln!("  Download: {}/s", format_speed(stats.download_speed));
            outln!("  Upload:   {}/s", format_speed(stats.upload_speed));
        }
    }

    Ok(())
}
