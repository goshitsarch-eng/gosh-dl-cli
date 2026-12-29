use anyhow::Result;
use gosh_dl::{DownloadState, DownloadStatus};

use crate::app::App;
use crate::cli::{OutputFormat, StatusArgs};
use crate::format::{format_duration, format_size};
use crate::out::clean;
use crate::util::{resolve_download_id, truncate_str};

pub async fn execute(args: StatusArgs, app: &App, output: OutputFormat) -> Result<()> {
    let id = resolve_download_id(&args.id, app.engine())?;

    let status = app
        .engine()
        .status(id)
        .ok_or_else(|| anyhow::anyhow!("Download not found: {}", args.id))?;

    match output {
        OutputFormat::Json | OutputFormat::JsonPretty => crate::out::json(&status, output)?,
        OutputFormat::Table => {
            print_detailed_status(&status, args.peers, args.files);
        }
    }

    Ok(())
}

fn print_detailed_status(status: &DownloadStatus, show_peers: bool, show_files: bool) {
    outln!("Download: {}", status.id.to_gid());
    outln!("Name: {}", clean(&status.metadata.name));
    outln!("Type: {:?}", status.kind);
    outln!("State: {}", clean(&format_state(&status.state)));
    outln!("Priority: {:?}", status.priority);
    outln!();

    // Progress section
    outln!("=== Progress ===");
    let total = status
        .progress
        .total_size
        .map(format_size)
        .unwrap_or_else(|| "Unknown".to_string());
    let completed = format_size(status.progress.completed_size);
    let percentage = status.progress.percentage();

    outln!("  Total Size: {}", total);
    outln!("  Downloaded: {} ({:.1}%)", completed, percentage);
    outln!(
        "  Download Speed: {}/s",
        format_size(status.progress.download_speed)
    );
    if status.progress.upload_speed > 0 {
        outln!(
            "  Upload Speed: {}/s",
            format_size(status.progress.upload_speed)
        );
    }

    if let Some(eta) = status.progress.eta_seconds {
        outln!("  ETA: {}", format_duration(eta));
    }

    outln!("  Connections: {}", status.progress.connections);
    outln!();

    // Location section
    outln!("=== Location ===");
    outln!("  Save Directory: {}", status.metadata.save_dir.display());
    if let Some(ref filename) = status.metadata.filename {
        outln!("  Filename: {}", clean(filename));
    }
    if let Some(ref url) = status.metadata.url {
        outln!("  URL: {}", clean(url));
    }
    if let Some(ref magnet) = status.metadata.magnet_uri {
        outln!("  Magnet: {}", truncate_str(magnet, 60));
    }
    if let Some(ref info_hash) = status.metadata.info_hash {
        outln!("  Info Hash: {}", info_hash);
    }
    outln!();

    // Torrent-specific info
    if let Some(ref torrent_info) = status.torrent_info {
        outln!("=== Torrent Info ===");
        outln!("  Pieces: {}", torrent_info.pieces_count);
        outln!("  Piece Size: {}", format_size(torrent_info.piece_length));
        outln!("  Files: {}", torrent_info.files.len());
        outln!("  Seeders: {}", status.progress.seeders);
        outln!("  Peers: {}", status.progress.peers);
        if torrent_info.private {
            outln!("  Private: Yes");
        }
        outln!();

        // File list
        if show_files && !torrent_info.files.is_empty() {
            outln!("=== Files ===");
            for file in &torrent_info.files {
                let progress = if file.size > 0 {
                    file.completed as f64 / file.size as f64 * 100.0
                } else {
                    100.0
                };
                let selected = if file.selected { "*" } else { " " };
                outln!(
                    "  [{}] {:3} {:>10} {:5.1}% {}",
                    selected,
                    file.index,
                    format_size(file.size),
                    progress,
                    clean(&file.path.to_string_lossy())
                );
            }
            outln!();
        }
    }

    // Peer list
    if show_peers {
        if let Some(ref peers) = status.peers {
            if !peers.is_empty() {
                outln!("=== Peers ({}) ===", peers.len());
                for peer in peers.iter().take(20) {
                    let client = peer.client.as_deref().unwrap_or("Unknown");
                    outln!(
                        "  {}:{} - {} - {}/s down, {}/s up - {:.1}%",
                        peer.ip,
                        peer.port,
                        clean(client),
                        format_size(peer.download_speed),
                        format_size(peer.upload_speed),
                        peer.progress * 100.0
                    );
                }
                if peers.len() > 20 {
                    outln!("  ... and {} more", peers.len() - 20);
                }
                outln!();
            }
        }
    }

    // Timestamps
    outln!("=== Timestamps ===");
    outln!(
        "  Created: {}",
        status.created_at.format("%Y-%m-%d %H:%M:%S")
    );
    if let Some(completed_at) = status.completed_at {
        outln!("  Completed: {}", completed_at.format("%Y-%m-%d %H:%M:%S"));
    }
}

/// Detailed format_state for status view — includes error message
fn format_state(state: &DownloadState) -> String {
    match state {
        DownloadState::Queued => "Queued".to_string(),
        DownloadState::Connecting => "Connecting".to_string(),
        DownloadState::Downloading => "Downloading".to_string(),
        DownloadState::Seeding => "Seeding".to_string(),
        DownloadState::Paused => "Paused".to_string(),
        DownloadState::Completed => "Completed".to_string(),
        DownloadState::Error {
            kind,
            message,
            retryable,
        } => {
            format!(
                "Error ({}{}): {}",
                crate::format::error_kind_label(kind),
                if *retryable { ", retryable" } else { "" },
                message
            )
        }
    }
}
