use anyhow::Result;
use gosh_dl::BatchResult;

use crate::app::App;
use crate::cli::{OutputFormat, PauseArgs};
use crate::util::resolve_download_ids;

pub async fn execute(args: PauseArgs, app: &App, output: OutputFormat) -> Result<i32> {
    // "all" delegates to the engine's batch API, which also holds queued
    // downloads so they don't get promoted into freed slots
    if args.ids.len() == 1 && args.ids[0].eq_ignore_ascii_case("all") {
        return super::batch::pause_all(app, output).await;
    }

    let mut result = BatchResult::default();
    for id in resolve_download_ids(&args.ids, app.engine(), |_| true)? {
        match app.engine().pause(id).await {
            Ok(()) => result.succeeded.push(id),
            Err(error) => result.failed.push((id, error)),
        }
    }
    super::batch::report(&result, &super::batch::PAUSE, output)
}
