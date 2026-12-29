use anyhow::{bail, Context, Result};
use gosh_dl::{DownloadEngine, DownloadId};
use std::path::{Path, PathBuf};

/// Process exit codes shared by direct-download and mirror modes
pub mod exit_codes {
    pub const SUCCESS: i32 = 0;
    pub const PARTIAL_FAILURE: i32 = 1;
    pub const TOTAL_FAILURE: i32 = 2;
    /// Ctrl+C
    pub const INTERRUPTED: i32 = 130;
    /// SIGTERM
    #[cfg(unix)]
    pub const TERMINATED: i32 = 143;
}

/// Parse a download ID string, supporting both full UUIDs and short GIDs.
///
/// The function tries the following in order:
/// 1. Parse as full UUID (e.g., "df5c1a3e-62bc-4678-8428-1b4fee2e24e2")
/// 2. Search engine's download list for a download with matching GID prefix
pub fn resolve_download_id(s: &str, engine: &DownloadEngine) -> Result<DownloadId> {
    // Try parsing as full UUID first
    if let Ok(uuid) = uuid::Uuid::parse_str(s) {
        return Ok(DownloadId::from_uuid(uuid));
    }

    // Every ID starts with the empty string: with a single download saved,
    // `gosh cancel "$UNSET" -y --delete` used to delete it.
    let normalized = s.trim().to_lowercase();
    if normalized.is_empty() {
        bail!("The download ID is empty");
    }

    // Try matching by GID prefix (search through downloads)
    let downloads = engine.list();

    let matches: Vec<_> = downloads
        .iter()
        .filter(|d| d.id.to_gid().to_lowercase().starts_with(&normalized))
        .collect();

    match matches.len() {
        0 => bail!("Download not found: {}", s),
        1 => Ok(matches[0].id),
        _ => {
            // Multiple matches - show them
            let ids: Vec<_> = matches.iter().map(|d| d.id.to_gid()).collect();
            bail!(
                "Ambiguous ID '{}' matches multiple downloads: {}. Please use a longer prefix or full UUID.",
                s,
                ids.join(", ")
            )
        }
    }
}

/// Resolve a mirror job ID string, supporting both full UUIDs and unique prefixes.
pub fn resolve_mirror_job_id(s: &str, engine: &DownloadEngine) -> Result<uuid::Uuid> {
    // Try parsing as full UUID first
    if let Ok(id) = uuid::Uuid::parse_str(s) {
        return Ok(id);
    }

    // Try matching by hex prefix (ignoring dashes)
    let normalized = s.to_lowercase().replace('-', "");
    if normalized.is_empty() || !normalized.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("Invalid mirror job ID: {}", s);
    }

    let jobs = engine.list_recursive_jobs();
    let matches: Vec<_> = jobs
        .iter()
        .filter(|j| j.id.simple().to_string().starts_with(&normalized))
        .collect();

    match matches.len() {
        0 => bail!("Mirror job not found: {}", s),
        1 => Ok(matches[0].id),
        _ => {
            let ids: Vec<_> = matches
                .iter()
                .map(|j| j.id.simple().to_string()[..8].to_string())
                .collect();
            bail!(
                "Ambiguous mirror job ID '{}' matches: {}. Use a longer prefix or full UUID.",
                s,
                ids.join(", ")
            )
        }
    }
}

/// Resolve multiple download IDs, with support for "all" keyword.
pub fn resolve_download_ids(
    ids: &[String],
    engine: &DownloadEngine,
    filter: impl Fn(&gosh_dl::DownloadStatus) -> bool,
) -> Result<Vec<DownloadId>> {
    if ids.len() == 1 && ids[0].to_lowercase() == "all" {
        let all = engine.list();
        return Ok(all
            .into_iter()
            .filter(|d| filter(d))
            .map(|d| d.id)
            .collect());
    }

    let mut resolved = Vec::new();
    for id in ids {
        let id = resolve_download_id(id, engine)?;
        if !resolved.contains(&id) {
            resolved.push(id);
        }
    }
    Ok(resolved)
}

/// Replace a leading `~` with the home directory. The shell does this for
/// arguments, but not for `--dir=~/x`, the config file, or the TUI.
pub fn expand_tilde(path: &Path) -> PathBuf {
    match (path.strip_prefix("~"), dirs::home_dir()) {
        (Ok(rest), Some(home)) if rest.as_os_str().is_empty() => home,
        (Ok(rest), Some(home)) => home.join(rest),
        _ => path.to_path_buf(),
    }
}

/// The absolute form of a directory given by the user. It is stored with the
/// download, which may be resumed from somewhere else.
pub fn absolute_dir(path: &Path) -> Result<PathBuf> {
    let path = expand_tilde(path);
    std::path::absolute(&path).with_context(|| format!("Invalid directory '{}'", path.display()))
}

/// Hand a parsed input to the engine and return the downloads it created.
///
/// Every input becomes exactly one download except a Metalink document,
/// which lists any number of files; each of those is queued with the
/// mirrors and checksum the document gives for it.
pub async fn submit_input(
    engine: &DownloadEngine,
    input: &crate::input::url_parser::ParsedInput,
    options: gosh_dl::DownloadOptions,
) -> Result<Vec<DownloadId>> {
    use crate::input::url_parser::ParsedInput;
    Ok(match input {
        ParsedInput::Http(url) => vec![engine.add_http(url, options).await?],
        ParsedInput::Magnet(uri) => vec![engine.add_magnet(uri, options).await?],
        ParsedInput::TorrentFile(path) => {
            let data = tokio::fs::read(path).await.map_err(|e| {
                anyhow::anyhow!("Failed to read torrent file {}: {}", path.display(), e)
            })?;
            vec![engine.add_torrent(&data, options).await?]
        }
        ParsedInput::Metalink(path) => {
            let ids = engine.add_metalink_file(path, options).await?;
            if ids.is_empty() {
                bail!(
                    "Metalink file {} lists no file with an HTTP(S) URL",
                    path.display()
                );
            }
            ids
        }
    })
}

/// Validate `--alt-url` values: extra URLs that serve the *same* file, used
/// by the engine for failover and for spreading segments across servers.
pub fn validate_alt_urls(
    alt_urls: &[String],
    inputs: &[crate::input::url_parser::ParsedInput],
) -> Result<()> {
    use crate::input::url_parser::ParsedInput;
    if alt_urls.is_empty() {
        return Ok(());
    }
    if inputs.len() != 1 || !matches!(inputs[0], ParsedInput::Http(_)) {
        bail!("--alt-url needs exactly one HTTP(S) download to be an alternative for");
    }
    for url in alt_urls {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            bail!("--alt-url must be an http(s) URL, got '{}'", url);
        }
    }
    Ok(())
}

/// Truncate a string to `max_len` bytes for display, appending "..." if
/// truncated. Safe for UTF-8 (always cuts on a char boundary) and for the
/// terminal (control characters are replaced).
pub fn truncate_str(s: &str, max_len: usize) -> String {
    let s = &*crate::out::clean(s);
    if s.len() <= max_len {
        return s.to_string();
    }
    if max_len < 3 {
        return s.chars().take(max_len).collect();
    }
    let end = s
        .char_indices()
        .map(|(i, _)| i)
        .take_while(|&i| i <= max_len - 3)
        .last()
        .unwrap_or(0);
    format!("{}...", &s[..end])
}

/// Validate an output filename, rejecting path traversal attempts.
pub fn sanitize_filename(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        bail!("Output filename cannot be empty");
    }
    let path = std::path::Path::new(name);
    for component in path.components() {
        match component {
            std::path::Component::ParentDir => {
                bail!("Output filename must not contain '..'")
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                bail!("Output filename must be relative, not absolute")
            }
            _ => {}
        }
    }
    Ok(name.to_string())
}

/// Parse a checksum string in the format "md5:HASH" or "sha256:HASH".
///
/// The hash is checked here: a truncated one can never match, and finding
/// that out after downloading the whole file is too late.
pub fn parse_checksum(s: &str) -> Result<gosh_dl::http::ExpectedChecksum> {
    use gosh_dl::http::ExpectedChecksum;
    let Some((algorithm, hash)) = s.trim().split_once(':') else {
        bail!("Invalid checksum format. Use 'md5:HASH' or 'sha256:HASH'")
    };
    let hash = hash.trim();
    let (digits, checksum) = match algorithm.to_ascii_lowercase().as_str() {
        "md5" => (32, ExpectedChecksum::md5(hash)),
        "sha256" | "sha-256" => (64, ExpectedChecksum::sha256(hash)),
        _ => bail!("Invalid checksum format. Use 'md5:HASH' or 'sha256:HASH'"),
    };
    if hash.len() != digits || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!(
            "Invalid {} checksum: expected {digits} hexadecimal digits, got '{hash}'",
            algorithm.to_ascii_lowercase()
        );
    }
    Ok(checksum)
}

/// Parse a size or a speed: a number with an optional K, M or G suffix
/// (powers of 1024), such as `512K`, `1.5M` or `10MB`. `KiB` and a trailing
/// `/s` are understood too.
pub fn parse_speed(s: &str) -> Result<u64> {
    let invalid = || {
        anyhow::anyhow!(
            "Invalid size or speed '{}'. Use a number with an optional K, M or G suffix, such as 500K or 1.5M",
            s.trim()
        )
    };
    let text = s.trim().to_ascii_uppercase();
    let text = text.strip_suffix("/S").unwrap_or(&text);
    let split = text
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(text.len());
    let (number, suffix) = text.split_at(split);
    let multiplier: u64 = match suffix.trim() {
        "" | "B" => 1,
        "K" | "KB" | "KIB" => 1 << 10,
        "M" | "MB" | "MIB" => 1 << 20,
        "G" | "GB" | "GIB" => 1 << 30,
        _ => return Err(invalid()),
    };
    let too_large = || anyhow::anyhow!("Speed value is too large");

    // Whole numbers stay exact; only a fraction goes through floating point.
    if number.contains('.') {
        let bytes = number.parse::<f64>().map_err(|_| invalid())? * multiplier as f64;
        if bytes >= u64::MAX as f64 {
            return Err(too_large());
        }
        // "0.0001" must not turn into 0, which means unlimited.
        return Ok(if bytes > 0.0 {
            (bytes as u64).max(1)
        } else {
            0
        });
    }
    match number.parse::<u64>() {
        Ok(number) => number.checked_mul(multiplier).ok_or_else(too_large),
        Err(e) if *e.kind() == std::num::IntErrorKind::PosOverflow => Err(too_large()),
        Err(_) => Err(invalid()),
    }
}

/// Parse "Name: Value" header arguments.
pub fn parse_headers(headers: &[String]) -> Result<Vec<(String, String)>> {
    headers
        .iter()
        .map(|header| match header.split_once(':') {
            Some((name, value)) if !name.trim().is_empty() => {
                Ok((name.trim().to_string(), value.trim().to_string()))
            }
            _ => bail!("Invalid header format '{}'. Expected 'Name: Value'", header),
        })
        .collect()
}

/// Parse a comma-separated file index list into a non-empty vector.
pub fn parse_selected_files(s: &str) -> Result<Vec<usize>> {
    let mut indices = Vec::new();

    for token in s.split(',') {
        let token = token.trim();
        if token.is_empty() {
            bail!("--select-files must contain comma-separated file indices");
        }

        let index = token.parse::<usize>().map_err(|_| {
            anyhow::anyhow!(
                "Invalid file index '{}'. --select-files expects integers.",
                token
            )
        })?;
        indices.push(index);
    }

    if indices.is_empty() {
        bail!("--select-files must contain at least one file index");
    }

    Ok(indices)
}

/// Validate an optional max-connections override.
pub fn validate_max_connections(max_connections: Option<usize>) -> Result<Option<usize>> {
    match max_connections {
        Some(0) => bail!("--max-connections must be at least 1"),
        other => Ok(other),
    }
}

/// Validate an optional seed ratio override.
pub fn validate_seed_ratio(seed_ratio: Option<f64>) -> Result<Option<f64>> {
    match seed_ratio {
        Some(ratio) if !ratio.is_finite() || ratio < 0.0 => {
            bail!("--seed-ratio must be a finite, non-negative number")
        }
        other => Ok(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_ascii() {
        assert_eq!(truncate_str("hello world", 11), "hello world");
        assert_eq!(truncate_str("hello world", 8), "hello...");
    }

    #[test]
    fn truncate_emoji() {
        // "Hello 🌍!" is 11 bytes (🌍 = 4 bytes)
        assert_eq!(truncate_str("Hello 🌍!", 11), "Hello 🌍!");
        assert_eq!(truncate_str("Hello 🌍!", 8), "Hello...");
        // 🌍 is 4 bytes at offset 6; including it + "..." = 13 bytes > 10
        assert_eq!(truncate_str("Hello 🌍!", 10), "Hello ...");
        // "Hi 🌍 bye" = 11 bytes; emoji preserved when room allows
        assert_eq!(truncate_str("Hi 🌍 bye", 11), "Hi 🌍 bye");
        assert_eq!(truncate_str("Hi 🌍 bye", 10), "Hi 🌍...");
    }

    #[test]
    fn truncate_cjk() {
        // Each CJK char is 3 bytes
        assert_eq!(truncate_str("你好世界", 12), "你好世界");
        assert_eq!(truncate_str("你好世界", 9), "你好...");
    }

    #[test]
    fn truncate_short() {
        assert_eq!(truncate_str("abc", 3), "abc");
        assert_eq!(truncate_str("abc", 2), "ab");
        assert_eq!(truncate_str("abc", 1), "a");
        assert_eq!(truncate_str("abc", 0), "");
    }

    #[test]
    fn sanitize_valid() {
        assert_eq!(sanitize_filename("file.zip").unwrap(), "file.zip");
        assert_eq!(sanitize_filename("sub/file.zip").unwrap(), "sub/file.zip");
    }

    #[test]
    fn sanitize_rejects_traversal() {
        assert!(sanitize_filename("../etc/passwd").is_err());
        assert!(sanitize_filename("foo/../../bar").is_err());
    }

    #[test]
    fn sanitize_rejects_absolute() {
        assert!(sanitize_filename("/etc/passwd").is_err());
    }

    #[test]
    fn sanitize_rejects_empty() {
        assert!(sanitize_filename("").is_err());
        assert!(sanitize_filename("   ").is_err());
    }

    #[test]
    fn test_parse_speed_bytes() {
        assert_eq!(parse_speed("1000").unwrap(), 1000);
    }

    #[test]
    fn test_parse_speed_k() {
        assert_eq!(parse_speed("1K").unwrap(), 1024);
        assert_eq!(parse_speed("2k").unwrap(), 2048);
    }

    #[test]
    fn test_parse_speed_m() {
        assert_eq!(parse_speed("1M").unwrap(), 1024 * 1024);
        assert_eq!(parse_speed("5m").unwrap(), 5 * 1024 * 1024);
    }

    #[test]
    fn test_parse_speed_g() {
        assert_eq!(parse_speed("1G").unwrap(), 1024 * 1024 * 1024);
    }

    #[test]
    fn test_parse_speed_invalid() {
        for text in [
            "abc", "", "K", "-1", "1.2.3M", "1.", ".", "5X", "1 2", "1e3",
        ] {
            let result = parse_speed(text);
            // "1." is a number to most people; everything else is not one.
            if text == "1." {
                assert_eq!(result.unwrap(), 1);
                continue;
            }
            let message = result.expect_err(text).to_string();
            assert!(
                message.contains("such as 500K or 1.5M"),
                "{text}: {message}"
            );
        }
    }

    #[test]
    fn speeds_accept_the_common_spellings() {
        for (text, bytes) in [
            ("0", 0),
            ("1.5M", 3 << 19),
            ("0.5k", 512),
            ("10MB", 10 << 20),
            ("10 MiB", 10 << 20),
            ("500KB/s", 500 << 10),
            ("100B", 100),
            ("0.0001", 1),
        ] {
            assert_eq!(parse_speed(text).unwrap(), bytes, "{text}");
        }
        for text in [
            "99999999999G",
            "99999999999999999999999",
            "9999999999999.5G",
        ] {
            assert!(parse_speed(text)
                .unwrap_err()
                .to_string()
                .contains("too large"));
        }
    }

    #[test]
    fn checksums_are_checked_before_the_download() {
        let md5 = "D41D8CD98F00B204E9800998ECF8427E";
        assert_eq!(
            parse_checksum(&format!("MD5:{md5}")).unwrap().value,
            md5.to_lowercase()
        );
        assert!(parse_checksum(&format!("sha-256: {}", "a".repeat(64))).is_ok());
        for bad in [
            "sha256:abc".to_string(),
            format!("sha256:{md5}"),
            format!("md5:{}", "g".repeat(32)),
            "md5:".to_string(),
            "sha1:abc".to_string(),
            md5.to_string(),
        ] {
            assert!(parse_checksum(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn tilde_and_relative_directories_are_resolved() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_tilde(Path::new("~/x/y")), home.join("x/y"));
        assert_eq!(expand_tilde(Path::new("~")), home);
        assert_eq!(expand_tilde(Path::new("/a/~/b")), Path::new("/a/~/b"));
        assert_eq!(expand_tilde(Path::new("~other/x")), Path::new("~other/x"));
        assert!(absolute_dir(Path::new("sub")).unwrap().is_absolute());
    }

    #[test]
    fn test_parse_selected_files() {
        assert_eq!(parse_selected_files("1, 2,3").unwrap(), vec![1, 2, 3]);
    }

    #[test]
    fn test_parse_selected_files_invalid() {
        assert!(parse_selected_files("1,a,3").is_err());
        assert!(parse_selected_files("").is_err());
        assert!(parse_selected_files("1,,3").is_err());
    }

    #[test]
    fn test_validate_max_connections() {
        assert_eq!(validate_max_connections(Some(4)).unwrap(), Some(4));
        assert!(validate_max_connections(Some(0)).is_err());
    }

    #[test]
    fn test_validate_seed_ratio() {
        assert_eq!(validate_seed_ratio(Some(1.5)).unwrap(), Some(1.5));
        assert!(validate_seed_ratio(Some(-1.0)).is_err());
        // NaN compares false against everything and used to slip through
        assert!(validate_seed_ratio(Some(f64::NAN)).is_err());
        assert!(validate_seed_ratio(Some(f64::INFINITY)).is_err());
    }
}
