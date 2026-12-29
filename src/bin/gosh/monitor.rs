//! Follow downloads in the foreground until every one of them has ended.

use anyhow::Result;
use gosh_dl::{DownloadEvent, DownloadId, DownloadState};
use indicatif::{MultiProgress, ProgressBar, ProgressDrawTarget, ProgressStyle};
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::broadcast::{error::RecvError, Receiver};

use crate::app::App;
use crate::config::StorageBackend;
use crate::format::{color_enabled, print_error, print_warning};
use crate::interrupt::Interrupt;
use crate::util::{exit_codes, truncate_str};

/// A download that did not make it, and why.
pub struct Failure {
    pub name: String,
    pub reason: String,
}

#[derive(Default)]
pub struct Outcome {
    pub completed: usize,
    pub failed: Vec<Failure>,
    /// Exit code of the signal that ended the wait early
    pub interrupted: Option<i32>,
}

impl Outcome {
    /// Say what went wrong and map the outcome to an exit code.
    ///
    /// The progress bars show errors too, but shortened, and not at all when
    /// stderr is not a terminal.
    pub fn report(&self) -> i32 {
        for failure in &self.failed {
            print_error(&format!("{}: {}", failure.name, failure.reason));
        }
        if let Some(code) = self.interrupted {
            return code;
        }
        let total = self.completed + self.failed.len();
        if self.failed.is_empty() {
            exit_codes::SUCCESS
        } else if self.completed > 0 {
            print_warning(&format!(
                "{}/{} downloads completed, {} failed",
                self.completed,
                total,
                self.failed.len()
            ));
            exit_codes::PARTIAL_FAILURE
        } else {
            if total > 1 {
                print_error(&format!("All {total} downloads failed"));
            }
            exit_codes::TOTAL_FAILURE
        }
    }
}

/// Progress bars on stderr; hidden by `--quiet` and when it is no terminal.
pub fn bars() -> MultiProgress {
    let multi = MultiProgress::new();
    if crate::out::is_quiet() {
        multi.set_draw_target(ProgressDrawTarget::hidden());
    }
    multi
}

/// A bar style that follows `--color` and `NO_COLOR` like everything else.
pub fn style(template: &str) -> Result<ProgressStyle> {
    let plain;
    let template = if color_enabled() {
        template
    } else {
        plain = template.replace(".green", "").replace(".cyan/blue", "");
        &plain
    };
    Ok(ProgressStyle::with_template(template)?.progress_chars("=> "))
}

struct Tracked {
    name: String,
    bar: ProgressBar,
    sized: bool,
}

/// Wait until every download has completed or failed, or the user interrupts.
/// Subscribe to `events` before starting the downloads.
pub async fn wait(
    app: &App,
    downloads: Vec<(DownloadId, String)>,
    mut events: Receiver<DownloadEvent>,
    mut interrupt: Interrupt,
) -> Result<Outcome> {
    let multi = bars();
    let spinner = style("{spinner:.green} {msg:<40} {bytes} ({bytes_per_sec})")?;
    let sized = style(
        "{spinner:.green} {msg:<40} [{bar:30.cyan/blue}] {bytes}/{total_bytes} ({bytes_per_sec}) ETA: {eta}",
    )?;

    let mut remaining: HashMap<DownloadId, Tracked> = HashMap::new();
    for (id, name) in downloads {
        remaining.entry(id).or_insert_with(|| {
            let bar = multi.add(ProgressBar::new(0));
            bar.set_style(spinner.clone());
            bar.set_message(truncate_str(&name, 40));
            bar.enable_steady_tick(Duration::from_millis(100));
            Tracked {
                name,
                bar,
                sized: false,
            }
        });
    }

    let mut outcome = Outcome::default();
    // Guards against events lost to a lagging receiver. The first tick is
    // immediate and picks up what ended before this function was called.
    let mut poll = tokio::time::interval(Duration::from_secs(2));
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    while !remaining.is_empty() {
        let event = tokio::select! {
            code = interrupt.recv() => {
                interrupt.exit_on_next();
                pause(app, remaining.keys().copied()).await;
                for download in remaining.values() {
                    download.bar.abandon_with_message("Interrupted");
                }
                if app.config.general.storage_backend != StorageBackend::None {
                    noteln!("Interrupted; unfinished downloads are saved. To continue: gosh resume all");
                }
                outcome.interrupted = Some(code);
                return Ok(outcome);
            }
            _ = poll.tick() => {
                reconcile(app, &mut remaining, &mut outcome);
                continue;
            }
            event = events.recv() => event,
        };

        match event {
            Ok(DownloadEvent::Progress { id, progress }) => {
                if let Some(download) = remaining.get_mut(&id) {
                    if let Some(total) = progress.total_size {
                        if !download.sized {
                            download.sized = true;
                            download.bar.set_style(sized.clone());
                        }
                        download.bar.set_length(total);
                    }
                    download.bar.set_position(progress.completed_size);
                }
            }
            Ok(DownloadEvent::StateChanged { id, new_state, .. }) => {
                if let Some(download) = remaining.get(&id) {
                    let name = &download.name;
                    match new_state {
                        DownloadState::Connecting => download
                            .bar
                            .set_message(format!("{} - Connecting...", truncate_str(name, 25))),
                        DownloadState::Downloading => {
                            download.bar.set_message(truncate_str(name, 40))
                        }
                        // The bar is full but the command keeps running.
                        DownloadState::Seeding => {
                            download
                                .bar
                                .set_message(format!("{} - Seeding", truncate_str(name, 30)));
                            noteln!(
                                "{}: downloaded; seeding to the configured ratio (Ctrl+C stops)",
                                truncate_str(name, 60)
                            );
                        }
                        _ => {}
                    }
                }
            }
            Ok(DownloadEvent::Completed { id }) => {
                if let Some(download) = remaining.remove(&id) {
                    completed(&download, &mut outcome);
                }
            }
            Ok(DownloadEvent::Failed { id, error, .. }) => {
                if let Some(download) = remaining.remove(&id) {
                    failed(download, error, &mut outcome);
                }
            }
            Ok(_) => {}
            Err(RecvError::Lagged(missed)) => {
                tracing::debug!("Missed {missed} engine events");
                reconcile(app, &mut remaining, &mut outcome);
            }
            Err(RecvError::Closed) => {
                reconcile(app, &mut remaining, &mut outcome);
                for (_, download) in remaining.drain() {
                    failed(download, "the engine stopped".into(), &mut outcome);
                }
            }
        }
    }

    Ok(outcome)
}

fn completed(download: &Tracked, outcome: &mut Outcome) {
    outcome.completed += 1;
    download
        .bar
        .finish_with_message(format!("{} - Done", truncate_str(&download.name, 33)));
}

fn failed(download: Tracked, reason: String, outcome: &mut Outcome) {
    download
        .bar
        .abandon_with_message(format!("{} - Failed", truncate_str(&download.name, 31)));
    outcome.failed.push(Failure {
        name: download.name,
        reason,
    });
}

/// Collect downloads that ended without us seeing the event.
fn reconcile(app: &App, remaining: &mut HashMap<DownloadId, Tracked>, outcome: &mut Outcome) {
    let ids: Vec<_> = remaining.keys().copied().collect();
    for id in ids {
        let reason = match app.engine().status(id).map(|status| status.state) {
            Some(DownloadState::Completed) => None,
            Some(DownloadState::Error { message, .. }) => Some(message),
            None => Some("it was removed".to_string()),
            Some(_) => continue,
        };
        let Some(download) = remaining.remove(&id) else {
            continue;
        };
        match reason {
            None => completed(&download, outcome),
            Some(reason) => failed(download, reason, outcome),
        }
    }
}

/// Pause unfinished downloads, keeping what is needed to resume them.
async fn pause(app: &App, ids: impl Iterator<Item = DownloadId>) {
    let running = |id| {
        app.engine().status(id).is_some_and(|status| {
            matches!(
                status.state,
                DownloadState::Queued
                    | DownloadState::Connecting
                    | DownloadState::Downloading
                    | DownloadState::Seeding
            )
        })
    };
    for id in ids {
        if running(id) {
            if let Err(e) = app.engine().pause(id).await {
                // Completion can race the pause request. Anything else must
                // not keep the other downloads from being saved.
                if running(id) {
                    print_warning(&format!("Could not pause {}: {e}", id.to_gid()));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failures(count: usize) -> Vec<Failure> {
        (0..count)
            .map(|i| Failure {
                name: format!("file{i}"),
                reason: "HTTP error: 404".into(),
            })
            .collect()
    }

    #[test]
    fn outcomes_map_to_the_documented_exit_codes() {
        for (completed, failed, interrupted, code) in [
            (2, 0, None, 0),
            (0, 0, None, 0),
            (1, 1, None, 1),
            (0, 1, None, 2),
            (0, 3, None, 2),
            (1, 1, Some(130), 130),
        ] {
            let outcome = Outcome {
                completed,
                failed: failures(failed),
                interrupted,
            };
            assert_eq!(outcome.report(), code);
        }
    }
}
