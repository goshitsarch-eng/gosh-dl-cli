use anyhow::{bail, Context, Result};
use gosh_dl::{DownloadId, DownloadOptions, DownloadState, DownloadStatus, EngineError};
use serde::Serialize;
use std::io::{self, BufRead};
use std::path::Path;

use crate::app::App;
use crate::cli::{AddArgs, OutputFormat};
use crate::format::print_error;
use crate::input::url_parser::{parse_input, ParsedInput};
use crate::interrupt::Interrupt;
use crate::monitor::{self, Failure};
use crate::output::table::print_add_results;
use crate::util::{
    absolute_dir, exit_codes, parse_checksum, parse_headers, parse_selected_files, parse_speed,
    sanitize_filename, submit_input, truncate_str, validate_alt_urls, validate_max_connections,
    validate_seed_ratio,
};

#[derive(Serialize)]
pub struct AddResult {
    pub id: String,
    pub input: String,
    pub kind: String,
    /// The input was already saved; this is the download it belongs to.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub existing: bool,
}

/// An input together with the options it is added with, checked and ready.
pub type Prepared = Vec<(ParsedInput, DownloadOptions)>;

pub async fn execute(args: AddArgs, app: &App, output: OutputFormat) -> Result<i32> {
    if !args.wait && app.config.general.storage_backend == crate::config::StorageBackend::None {
        bail!("Adding without --wait requires persistent storage; use --wait to download now");
    }
    let prepared = prepare(&args)?;

    let (results, code) = if args.wait {
        run(app, prepared).await?
    } else {
        let (added, failed) = submit_all(app, prepared, false).await;
        for failure in &failed {
            print_error(&format!("{}: {}", failure.name, failure.reason));
        }
        let code = match (added.is_empty(), failed.is_empty()) {
            (_, true) => exit_codes::SUCCESS,
            (false, false) => exit_codes::PARTIAL_FAILURE,
            (true, false) => exit_codes::TOTAL_FAILURE,
        };
        if !added.is_empty() {
            noteln!("Saved downloads paused. Run 'gosh resume all' or resume them in the TUI; no background process is running.");
        }
        (into_results(added), code)
    };

    match output {
        OutputFormat::Table => print_add_results(&results),
        format => crate::out::json(&results, format)?,
    }
    Ok(code)
}

/// Add downloads and stay in the foreground until they have ended. Shared by
/// `gosh <URL>` and `gosh add --wait`.
pub async fn run(app: &App, prepared: Prepared) -> Result<(Vec<AddResult>, i32)> {
    // Subscribe BEFORE adding so a fast download finishing immediately can't
    // complete before we start listening (missed-event hang)
    let events = app.subscribe();
    let interrupt = Interrupt::listen()?;
    let (added, failed) = submit_all(app, prepared, true).await;

    let downloads = added.iter().map(|a| (a.id, a.name.clone())).collect();
    let mut outcome = monitor::wait(app, downloads, events, interrupt).await?;
    outcome.failed.splice(0..0, failed);
    Ok((into_results(added), outcome.report()))
}

/// Collect the inputs and validate everything about them, so that nothing is
/// stored or started when the command line has a mistake in it.
pub fn prepare(args: &AddArgs) -> Result<Prepared> {
    let mut urls = args.urls.clone();

    // '-' stands for stdin
    if urls.iter().any(|u| u == "-") {
        urls.retain(|u| u != "-");
        urls.extend(url_lines(io::stdin().lock()).context("Failed to read URLs from stdin")?);
    }
    if let Some(ref file) = args.input_file {
        urls.extend(read_urls_from_file(file)?);
    }
    if urls.is_empty() {
        bail!("No URLs provided. Use positional arguments, -i <file>, or pipe to stdin with '-'");
    }

    let inputs: Vec<ParsedInput> = urls.iter().map(|u| parse_input(u)).collect::<Result<_>>()?;
    validate_alt_urls(&args.alt_urls, &inputs)?;
    validate_single_file_options(args, &inputs)?;

    inputs
        .into_iter()
        .map(|input| {
            let mut options = build_options(args, &input)?;
            options.start_paused = !args.wait;
            Ok((input, options))
        })
        .collect()
}

/// `--out` and `--checksum` describe one file. Applied to several inputs the
/// checksum made all but one of them fail after downloading, and both were
/// silently ignored for inputs that bring their own names and hashes.
fn validate_single_file_options(args: &AddArgs, inputs: &[ParsedInput]) -> Result<()> {
    let given = [
        ("-o/--out", args.out.is_some()),
        ("--checksum", args.checksum.is_some()),
    ];
    for (flag, _) in given.iter().filter(|(_, given)| *given) {
        if inputs.len() > 1 {
            bail!("Cannot use {flag} with multiple downloads. Add the file it is for on its own.");
        }
        match inputs[0] {
            ParsedInput::Http(_) => {}
            ParsedInput::Metalink(_) => {
                bail!(
                    "Cannot use {flag} with a Metalink file: it lists its own names and checksums"
                )
            }
            ParsedInput::Magnet(_) | ParsedInput::TorrentFile(_) => {
                bail!("Cannot use {flag} with a torrent: it defines its own names and piece hashes")
            }
        }
    }
    Ok(())
}

struct Added {
    id: DownloadId,
    name: String,
    kind: &'static str,
    existing: bool,
}

fn into_results(added: Vec<Added>) -> Vec<AddResult> {
    added
        .into_iter()
        .map(|a| AddResult {
            id: a.id.to_gid(),
            input: a.name,
            kind: a.kind.to_string(),
            existing: a.existing,
        })
        .collect()
}

/// Hand every input to the engine. One that is refused does not affect the
/// others: they may already be stored or running.
async fn submit_all(app: &App, prepared: Prepared, start: bool) -> (Vec<Added>, Vec<Failure>) {
    let mut added: Vec<Added> = Vec::new();
    let mut failed = Vec::new();
    for (input, options) in prepared {
        match submit(app, &input, options, start).await {
            Ok(downloads) => {
                for download in downloads {
                    // The same torrent can be named twice in one command.
                    if !added.iter().any(|a| a.id == download.id) {
                        added.push(download);
                    }
                }
            }
            Err(e) => failed.push(Failure {
                name: input.display(),
                reason: format!("{e:#}"),
            }),
        }
    }
    (added, failed)
}

async fn submit(
    app: &App,
    input: &ParsedInput,
    options: DownloadOptions,
    start: bool,
) -> Result<Vec<Added>> {
    let entry = |id, name, existing| Added {
        id,
        name,
        kind: input.kind(),
        existing,
    };

    // Running the same command again after Ctrl+C continues the download
    // instead of starting a second one next to it.
    if let (true, ParsedInput::Http(url)) = (start && app.exclusive, input) {
        let saved = app.engine().list();
        if let Some(saved) = saved.iter().find(|s| continues(s, url, &options, app)) {
            if options.max_download_speed.is_some() {
                let limit = options.max_download_speed;
                app.engine().set_speed_limits(saved.id, limit, None).await?;
            }
            app.engine().resume(saved.id).await?;
            noteln!(
                "Continuing saved download {} of {} ({:.0}% done)",
                saved.id.to_gid(),
                truncate_str(&saved.metadata.name, 60),
                saved.progress.percentage()
            );
            return Ok(vec![entry(saved.id, input.display(), true)]);
        }
    }

    let ids = match submit_input(app.engine(), input, options).await {
        Ok(ids) => ids,
        Err(e) => {
            // The engine keeps one entry per torrent and names it here.
            let Some(EngineError::AlreadyExists(gid)) = e.downcast_ref() else {
                return Err(e);
            };
            let id = crate::util::resolve_download_id(gid, app.engine())?;
            noteln!(
                "{} is already saved as {gid}; new options are not applied to it",
                truncate_str(&input.display(), 60)
            );
            if start {
                start_saved(app, id).await?;
            }
            return Ok(vec![entry(id, input.display(), true)]);
        }
    };

    // A Metalink document expands to one download per listed file.
    let several = matches!(input, ParsedInput::Metalink(_));
    Ok(ids
        .into_iter()
        .map(|id| {
            let name = app.engine().status(id).map(|s| s.metadata.name);
            let name = name.filter(|_| several).unwrap_or_else(|| input.display());
            entry(id, name, false)
        })
        .collect())
}

/// Get a download that is already in the queue going again.
async fn start_saved(app: &App, id: DownloadId) -> Result<()> {
    let state = app.engine().status(id).map(|s| s.state);
    match state {
        Some(DownloadState::Paused | DownloadState::Error { .. }) if !app.exclusive => bail!(
            "it is saved as {}, and another gosh process may be downloading it",
            id.to_gid()
        ),
        Some(DownloadState::Paused | DownloadState::Error { .. }) => {
            app.engine().resume(id).await?
        }
        // Finished before; fetch it again only if the files are gone or bad.
        Some(DownloadState::Completed) => {
            app.engine().repair(id).await?;
        }
        _ => {}
    }
    Ok(())
}

/// Whether a saved, unfinished download is what `url` with `options` asks
/// for. Any difference that could change the resulting file, or the access
/// to it, means it is not.
fn continues(saved: &DownloadStatus, url: &str, options: &DownloadOptions, app: &App) -> bool {
    let meta = &saved.metadata;
    let save_dir = options.save_dir.as_ref();
    let same_name = match (&options.filename, &meta.filename) {
        (Some(wanted), saved) => saved.as_ref() == Some(wanted),
        (None, None) => true,
        (None, Some(saved)) => {
            options.prefer_server_filename || Some(saved) == url_file_name(url).as_ref()
        }
    };
    let checksum = |c: &gosh_dl::http::ExpectedChecksum| (c.algorithm, c.value.clone());

    matches!(
        saved.state,
        DownloadState::Paused | DownloadState::Error { .. }
    ) && meta.url.as_deref() == Some(url)
        && meta.save_dir == *save_dir.unwrap_or(&app.config.general.download_dir)
        && same_name
        && meta.user_agent == options.user_agent
        && meta.referer == options.referer
        && meta.headers == options.headers
        && meta.cookies == options.cookies.clone().unwrap_or_default()
        && meta.checksum.as_ref().map(checksum) == options.checksum.as_ref().map(checksum)
        && meta.mirrors == options.mirrors
}

/// The name the engine takes from a URL: its last path segment, decoded.
fn url_file_name(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?.split_once("://")?.1;
    let (_, segment) = path.rsplit_once('/')?;
    let name = urlencoding::decode(segment)
        .map(|name| name.into_owned())
        .unwrap_or_else(|_| segment.to_string());
    (!name.is_empty()).then_some(name)
}

/// One URL per line; blank lines and `#` comments are skipped.
fn url_lines(reader: impl BufRead) -> io::Result<Vec<String>> {
    let mut urls = Vec::new();
    for line in reader.lines() {
        let line = line?;
        // Windows editors like to start a file with a byte order mark.
        let line = line.trim_start_matches('\u{feff}').trim();
        if !line.is_empty() && !line.starts_with('#') {
            urls.push(line.to_string());
        }
    }
    Ok(urls)
}

fn read_urls_from_file(path: &Path) -> Result<Vec<String>> {
    std::fs::File::open(path)
        .and_then(|file| url_lines(io::BufReader::new(file)))
        .with_context(|| format!("Failed to read input file: {}", path.display()))
}

fn build_options(args: &AddArgs, input: &ParsedInput) -> Result<DownloadOptions> {
    let mut options = DownloadOptions {
        priority: args.priority.to_engine_priority(),
        save_dir: args.dir.as_deref().map(absolute_dir).transpose()?,
        filename: args.out.as_deref().map(sanitize_filename).transpose()?,
        user_agent: args.user_agent.clone(),
        referer: args.referer.clone(),
        headers: parse_headers(&args.headers)?,
        cookies: (!args.cookies.is_empty()).then(|| args.cookies.clone()),
        checksum: args.checksum.as_deref().map(parse_checksum).transpose()?,
        max_connections: validate_max_connections(args.max_connections)?,
        max_download_speed: args.max_speed.as_deref().map(parse_speed).transpose()?,
        ..Default::default()
    };

    if matches!(input, ParsedInput::Http(_)) {
        options.mirrors = args.alt_urls.clone();
        options.prefer_server_filename = args.content_disposition;
    }

    // Torrent-specific options
    let selected_files = args
        .select_files
        .as_deref()
        .map(parse_selected_files)
        .transpose()?;
    let seed_ratio = validate_seed_ratio(args.seed_ratio)?;
    if matches!(input, ParsedInput::Magnet(_) | ParsedInput::TorrentFile(_)) {
        options.sequential = args.sequential.then_some(true);
        options.selected_files = selected_files;
        options.seed_ratio = seed_ratio;
    }

    Ok(options)
}

/// Follow downloads that were just resumed or restarted.
pub async fn wait_for_completion(
    app: &App,
    ids: &[DownloadId],
    events: tokio::sync::broadcast::Receiver<gosh_dl::DownloadEvent>,
    interrupt: Interrupt,
) -> Result<i32> {
    if ids.is_empty() {
        return Ok(exit_codes::SUCCESS);
    }
    let name = |id: &DownloadId| {
        let status = app.engine().status(*id);
        status.map_or_else(|| id.to_gid(), |s| s.metadata.name)
    };
    let downloads = ids.iter().map(|id| (*id, name(id))).collect();
    let outcome = monitor::wait(app, downloads, events, interrupt).await?;
    Ok(outcome.report())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_lists_skip_comments_and_marks_but_not_errors() {
        let list = "\u{feff}https://a/1\r\n\n  # note\n https://a/2 \n";
        assert_eq!(
            url_lines(list.as_bytes()).unwrap(),
            ["https://a/1", "https://a/2"]
        );
        // Used to be dropped silently, and with it the download.
        assert!(url_lines(&b"https://a/1\nhttps://a/\xff\n"[..]).is_err());
    }

    #[test]
    fn file_names_are_taken_from_urls_like_the_engine_does() {
        for (url, name) in [
            (
                "https://a/x/file%20name.zip?token=1/2#part",
                Some("file name.zip"),
            ),
            ("https://a/x/", None),
            ("https://a", None),
        ] {
            assert_eq!(url_file_name(url).as_deref(), name, "{url}");
        }
    }
}
