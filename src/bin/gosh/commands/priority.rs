use anyhow::Result;

use crate::app::App;
use crate::cli::{LimitArgs, OutputFormat, PriorityArgs};
use crate::format::format_speed;
use crate::util::{parse_speed, resolve_download_id};

pub async fn execute(args: PriorityArgs, app: &App, output: OutputFormat) -> Result<()> {
    let id = resolve_download_id(&args.id, app.engine())?;
    let priority = args.priority.to_engine_priority();

    app.engine().set_priority(id, priority)?;

    match output {
        OutputFormat::Table => sayln!("Set priority of {} to {:?}", id.to_gid(), args.priority),
        format => crate::out::json(
            &serde_json::json!({"id": id.to_gid(), "priority": priority}),
            format,
        )?,
    }
    Ok(())
}

/// `gosh limit`: a download's own speed limits, kept until changed.
pub async fn limit(args: LimitArgs, app: &App, output: OutputFormat) -> Result<()> {
    let id = resolve_download_id(&args.id, app.engine())?;
    let parse = |speed: &Option<String>| -> Result<Option<u64>> {
        let bytes = match speed.as_deref() {
            None | Some("none" | "unlimited") => None,
            Some(speed) => Some(parse_speed(speed)?),
        };
        Ok(bytes.filter(|bytes| *bytes > 0))
    };
    let (down, up) = (parse(&args.down)?, parse(&args.up)?);

    app.engine().set_speed_limits(id, down, up).await?;

    let show = |limit: Option<u64>| {
        limit.map_or("unlimited".to_string(), |b| {
            format!("{}/s", format_speed(b))
        })
    };
    match output {
        OutputFormat::Table => sayln!(
            "Limits of {}: download {}, upload {}",
            id.to_gid(),
            show(down),
            show(up)
        ),
        format => crate::out::json(
            &serde_json::json!({"id": id.to_gid(), "download_limit": down, "upload_limit": up}),
            format,
        )?,
    }
    Ok(())
}
