use anyhow::Result;
use gosh_dl::BatchResult;

use crate::app::App;
use crate::cli::{CancelAllArgs, CancelArgs, OutputFormat};
use crate::util::{exit_codes, resolve_download_ids};

pub async fn execute(args: CancelArgs, app: &App, output: OutputFormat) -> Result<i32> {
    // "all" delegates to the engine's batch API
    if args.ids.len() == 1 && args.ids[0].eq_ignore_ascii_case("all") {
        let args = CancelAllArgs {
            delete_files: args.delete,
            yes: args.yes,
        };
        return super::batch::cancel_all(args, app, output).await;
    }

    let ids = resolve_download_ids(&args.ids, app.engine(), |_| true)?;

    if !args.yes {
        let action = if args.delete {
            "Cancel and DELETE THE FILES of"
        } else {
            "Cancel"
        };
        if !crate::out::confirm(&format!("{action} {} download(s)?", ids.len()))? {
            return Ok(exit_codes::PARTIAL_FAILURE);
        }
    }

    let mut result = BatchResult::default();
    for id in ids {
        match app.engine().cancel(id, args.delete).await {
            Ok(()) => result.succeeded.push(id),
            Err(error) => result.failed.push((id, error)),
        }
    }
    super::batch::report(&result, &super::batch::CANCEL, output)
}
