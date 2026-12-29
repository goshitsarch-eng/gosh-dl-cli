use anyhow::{Context, Result};
use chrono::Weekday;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, Item, TableLike};

use crate::util::parse_speed;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CliConfig {
    pub general: GeneralConfig,
    pub engine: EngineSettings,
    pub tui: TuiConfig,
    pub schedule: ScheduleConfig,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ScheduleConfig {
    pub rules: Vec<ScheduleRuleConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleRuleConfig {
    pub start_hour: u8,
    pub end_hour: u8,
    pub days: String,
    pub download_limit: Option<String>,
    pub upload_limit: Option<String>,
    /// Disabled rules stay in the file but are not handed to the engine.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

// Only the TUI asks which rule is in force; the engine gets the rules
// themselves through `to_engine_config`.
#[cfg(feature = "tui")]
impl ScheduleRuleConfig {
    /// The weekdays this rule applies to (empty = every day).
    pub fn weekdays(&self) -> Vec<Weekday> {
        parse_schedule_days(&self.days)
    }

    /// Whether the rule covers `hour` on `weekday`, with the engine's own
    /// matching rules (inclusive end hour, ranges may wrap past midnight).
    pub fn matches(&self, hour: u8, weekday: Weekday) -> bool {
        gosh_dl::ScheduleRule::new(self.start_hour, self.end_hour, self.weekdays(), None, None)
            .matches(hour, weekday)
    }
}

/// What to do when a finished HTTP download's name is already taken.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileConflict {
    /// Replace the existing file
    #[default]
    Overwrite,
    /// Keep it and save as `name (1).ext`
    Rename,
    /// Keep it, fail the download and leave the data in the `.part` file
    Fail,
}

impl FileConflict {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Overwrite => "overwrite",
            Self::Rename => "rename",
            Self::Fail => "fail",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "overwrite" => Ok(Self::Overwrite),
            "rename" => Ok(Self::Rename),
            "fail" => Ok(Self::Fail),
            other => anyhow::bail!(
                "Invalid conflict policy '{}'. Expected: overwrite, rename, fail",
                other
            ),
        }
    }

    pub fn to_engine(self) -> gosh_dl::FileConflictPolicy {
        match self {
            Self::Overwrite => gosh_dl::FileConflictPolicy::Overwrite,
            Self::Rename => gosh_dl::FileConflictPolicy::Rename,
            Self::Fail => gosh_dl::FileConflictPolicy::Fail,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    /// Default download directory
    pub download_dir: PathBuf,

    /// Database path for persistence
    pub database_path: PathBuf,

    /// Persistence backend: sqlite (default), file (JSON sidecars), none
    pub storage_backend: StorageBackend,

    /// What to do when a finished HTTP download's name is already taken:
    /// overwrite (default), rename, fail
    pub file_conflict: FileConflict,

    /// Log file path (None = stderr only)
    pub log_file: Option<PathBuf>,

    /// Log level (trace, debug, info, warn, error)
    pub log_level: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageBackend {
    /// SQLite database at `general.database_path`
    #[default]
    Sqlite,
    /// One JSON sidecar file per download (aria2 control-file analog),
    /// stored next to the database path in a `state/` directory
    File,
    /// No persistence; downloads are lost on exit
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineSettings {
    /// Maximum concurrent downloads
    pub max_concurrent_downloads: usize,

    /// Maximum connections per download
    pub max_connections_per_download: usize,

    /// Minimum segment size in bytes
    pub min_segment_size: u64,

    /// Global download speed limit (bytes/sec, None = unlimited)
    pub global_download_limit: Option<u64>,

    /// Global upload speed limit (bytes/sec, None = unlimited)
    pub global_upload_limit: Option<u64>,

    /// User agent string
    pub user_agent: String,

    /// Enable DHT for BitTorrent
    pub enable_dht: bool,

    /// Enable Peer Exchange for BitTorrent
    pub enable_pex: bool,

    /// Enable Local Peer Discovery for BitTorrent
    pub enable_lpd: bool,

    /// Maximum peers per torrent
    pub max_peers: usize,

    /// Default seed ratio (upload/download)
    pub seed_ratio: f64,

    /// HTTP proxy URL (http://, https://, or socks5://)
    pub proxy_url: Option<String>,

    /// Connect timeout in seconds
    pub connect_timeout: u64,

    /// Read timeout in seconds
    pub read_timeout: u64,

    /// Retries after a failed HTTP attempt (0 = try once, never retry)
    pub max_retries: usize,

    /// Accept invalid TLS certificates (insecure)
    pub accept_invalid_certs: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TuiConfig {
    /// Refresh rate in milliseconds
    pub refresh_rate_ms: u64,

    /// Color theme (dark, light)
    pub theme: String,

    /// Show speed graph
    pub show_speed_graph: bool,

    /// Show peer list for torrents
    pub show_peers: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        let download_dir = dirs::download_dir().unwrap_or_else(|| PathBuf::from("."));

        let data_dir = directories::ProjectDirs::from("com", "gosh", "gosh-dl")
            .map(|dirs| dirs.data_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));

        Self {
            download_dir,
            database_path: data_dir.join("gosh.db"),
            storage_backend: StorageBackend::default(),
            file_conflict: FileConflict::default(),
            log_file: None,
            // `-v` means "info"; at the default level it must add something.
            log_level: "warn".to_string(),
        }
    }
}

impl Default for EngineSettings {
    fn default() -> Self {
        Self {
            max_concurrent_downloads: 5,
            max_connections_per_download: 8,
            min_segment_size: 1024 * 1024, // 1 MiB
            global_download_limit: None,
            global_upload_limit: None,
            user_agent: format!("gosh-dl/{}", env!("CARGO_PKG_VERSION")),
            enable_dht: true,
            enable_pex: true,
            enable_lpd: true,
            max_peers: 55,
            seed_ratio: 1.0,
            proxy_url: None,
            connect_timeout: 30,
            read_timeout: 60,
            max_retries: 3,
            accept_invalid_certs: false,
        }
    }
}

impl Default for TuiConfig {
    fn default() -> Self {
        Self {
            refresh_rate_ms: 250,
            theme: "dark".to_string(),
            show_speed_graph: true,
            show_peers: true,
        }
    }
}

impl CliConfig {
    /// Load configuration from file or use defaults, exactly as written:
    /// see [`Self::resolve_paths`] and [`Self::validate`].
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let config_path = path.map(PathBuf::from).unwrap_or_else(Self::default_path);

        if config_path.exists() {
            let contents = std::fs::read_to_string(&config_path).with_context(|| {
                format!("Failed to read config file: {}", config_path.display())
            })?;

            toml::from_str(&contents)
                .with_context(|| format!("Failed to parse config file: {}", config_path.display()))
        } else {
            Ok(Self::default())
        }
    }

    /// Get the default configuration file path
    pub fn default_path() -> PathBuf {
        directories::ProjectDirs::from("com", "gosh", "gosh-dl")
            .map(|dirs| dirs.config_dir().join("config.toml"))
            .unwrap_or_else(|| PathBuf::from("gosh-config.toml"))
    }

    /// Apply environment variable overrides (proxy)
    pub fn apply_env_overrides(&mut self) {
        // Setting a variable to nothing is the usual way to switch it off.
        let set = |value: &String| !value.trim().is_empty();
        self.engine.proxy_url = self.engine.proxy_url.take().filter(set).or_else(|| {
            [
                "HTTPS_PROXY",
                "https_proxy",
                "HTTP_PROXY",
                "http_proxy",
                "ALL_PROXY",
                "all_proxy",
            ]
            .into_iter()
            .find_map(|name| std::env::var(name).ok().filter(set))
        });
    }

    /// Expand `~` and make the download directory absolute. It is stored
    /// with every download, which may be resumed from another directory.
    pub fn resolve_paths(&mut self) -> Result<()> {
        let general = &mut self.general;
        general.download_dir = crate::util::absolute_dir(&general.download_dir)?;
        general.database_path = crate::util::expand_tilde(&general.database_path);
        general.log_file = general.log_file.as_deref().map(crate::util::expand_tilde);
        Ok(())
    }

    /// Validate configuration values, returning an error for invalid settings
    pub fn validate(&self) -> Result<()> {
        if !matches!(
            self.general.log_level.as_str(),
            "off" | "error" | "warn" | "info" | "debug" | "trace"
        ) {
            anyhow::bail!("general.log_level must be off, error, warn, info, debug, or trace");
        }
        if !matches!(
            self.tui.theme.to_lowercase().as_str(),
            "dark" | "light" | "mocha" | "latte" | "macchiato"
        ) {
            anyhow::bail!("tui.theme must be dark, light, mocha, latte, or macchiato");
        }
        if self.engine.max_concurrent_downloads == 0 {
            anyhow::bail!("engine.max_concurrent_downloads must be at least 1");
        }
        if self.engine.max_connections_per_download == 0 {
            anyhow::bail!("engine.max_connections_per_download must be at least 1");
        }
        if self.engine.max_peers == 0 {
            anyhow::bail!("engine.max_peers must be at least 1");
        }
        if self.engine.connect_timeout == 0 {
            anyhow::bail!("engine.connect_timeout must be at least 1");
        }
        if self.engine.read_timeout == 0 {
            anyhow::bail!("engine.read_timeout must be at least 1");
        }
        if self.tui.refresh_rate_ms == 0 {
            anyhow::bail!("tui.refresh_rate_ms must be at least 1");
        }
        if self.engine.max_retries > u32::MAX as usize {
            anyhow::bail!("engine.max_retries must be at most {}", u32::MAX);
        }
        if self.engine.min_segment_size == 0 {
            anyhow::bail!("engine.min_segment_size must be at least 1");
        }
        if self.engine.user_agent.trim().is_empty() {
            anyhow::bail!("engine.user_agent must not be empty");
        }
        if !self.engine.seed_ratio.is_finite() || self.engine.seed_ratio < 0.0 {
            anyhow::bail!("engine.seed_ratio must be finite and non-negative");
        }
        for (i, rule) in self.schedule.rules.iter().enumerate() {
            let days = rule.days.trim().to_ascii_lowercase();
            if !matches!(days.as_str(), "all" | "" | "weekdays" | "weekends")
                && !days.split(',').all(|day| {
                    matches!(
                        day.trim(),
                        "mon" | "tue" | "wed" | "thu" | "fri" | "sat" | "sun"
                    )
                })
            {
                anyhow::bail!("schedule.rules[{}].days contains an invalid day", i);
            }
            for limit in [&rule.download_limit, &rule.upload_limit]
                .into_iter()
                .flatten()
            {
                parse_speed(limit)
                    .with_context(|| format!("Invalid speed in schedule.rules[{}]", i))?;
            }
            if rule.start_hour > 23 {
                anyhow::bail!("schedule.rules[{}].start_hour must be 0-23", i);
            }
            if rule.end_hour > 23 {
                anyhow::bail!("schedule.rules[{}].end_hour must be 0-23", i);
            }
        }
        Ok(())
    }

    /// Convert to engine configuration
    pub fn to_engine_config(&self) -> gosh_dl::config::EngineConfig {
        gosh_dl::config::EngineConfig {
            download_dir: self.general.download_dir.clone(),
            max_concurrent_downloads: self.engine.max_concurrent_downloads,
            max_connections_per_download: self.engine.max_connections_per_download,
            min_segment_size: self.engine.min_segment_size,
            global_download_limit: self.engine.global_download_limit,
            global_upload_limit: self.engine.global_upload_limit,
            schedule_rules: self
                .schedule
                .rules
                .iter()
                .filter(|r| r.enabled)
                .map(|r| {
                    let days = parse_schedule_days(&r.days);
                    let dl = r.download_limit.as_ref().and_then(|s| parse_speed(s).ok());
                    let ul = r.upload_limit.as_ref().and_then(|s| parse_speed(s).ok());
                    gosh_dl::ScheduleRule::new(r.start_hour, r.end_hour, days, dl, ul)
                })
                .collect(),
            user_agent: self.engine.user_agent.clone(),
            enable_dht: self.engine.enable_dht,
            enable_pex: self.engine.enable_pex,
            enable_lpd: self.engine.enable_lpd,
            max_peers: self.engine.max_peers,
            seed_ratio: self.engine.seed_ratio,
            // Only the sqlite backend uses the engine's built-in database;
            // file/none are wired up via DownloadEngine::with_storage
            database_path: if self.general.storage_backend == StorageBackend::Sqlite {
                Some(self.general.database_path.clone())
            } else {
                None
            },
            http: gosh_dl::config::HttpConfig {
                connect_timeout: self.engine.connect_timeout,
                read_timeout: self.engine.read_timeout,
                max_redirects: 10,
                max_retries: self.engine.max_retries,
                retry_delay_ms: 1000,
                max_retry_delay_ms: 30000,
                accept_invalid_certs: self.engine.accept_invalid_certs,
                proxy_url: self.engine.proxy_url.clone(),
            },
            torrent: gosh_dl::config::TorrentConfig::default(),
        }
    }

    /// Write the settings that differ between `before` and `after` to the
    /// file, and leave the rest of it alone, comments included.
    ///
    /// Saving `after` as a whole would make everything permanent that only
    /// applies to this run (`--insecure`, `--proxy`, a proxy from the
    /// environment), and freeze every default at its current value.
    #[cfg(feature = "tui")]
    pub fn save_changes(path: Option<&Path>, before: &Self, after: &Self) -> Result<()> {
        let table = |config: &Self| toml::Table::try_from(config);
        let (before, after) = (table(before)?, table(after)?);
        edit_file(path, |doc| {
            let items = toml::to_string(&after)?.parse::<DocumentMut>()?;
            apply_changes(doc.as_table_mut(), &before, &after, items.as_table());
            Ok(())
        })
    }

    /// Write a single setting, taken from `config`, to the file.
    ///
    /// This does not need the rest of the file to make sense, so it can also
    /// repair one that has an invalid value.
    pub fn save_key(path: Option<&Path>, key: &str, config: &Self) -> Result<()> {
        let items = toml::to_string(config)?.parse::<DocumentMut>()?;
        let (section, name) = key.split_once('.').context("Invalid configuration key")?;
        let value = items.get(section).and_then(|table| table.get(name));
        edit_file(path, |doc| {
            let table = doc
                .as_table_mut()
                .entry(section)
                .or_insert_with(toml_edit::table)
                .as_table_like_mut()
                .with_context(|| format!("'{section}' is not a table in the config file"))?;
            match value {
                Some(value) => set_item(table, name, value),
                None => drop(table.remove(name)),
            }
            Ok(())
        })
    }
}

fn edit_file(path: Option<&Path>, edit: impl FnOnce(&mut DocumentMut) -> Result<()>) -> Result<()> {
    let path = path.map_or_else(CliConfig::default_path, PathBuf::from);
    let text = match std::fs::read_to_string(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        text => text.with_context(|| format!("Failed to read config file: {}", path.display()))?,
    };
    let mut doc = text
        .parse::<DocumentMut>()
        .with_context(|| format!("Failed to parse config file: {}", path.display()))?;
    edit(&mut doc)?;

    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create config directory: {}", parent.display()))?;
    }
    std::fs::write(&path, doc.to_string())
        .with_context(|| format!("Failed to write config file: {}", path.display()))
}

/// Set a key, keeping a comment that follows the old value.
fn set_item(table: &mut dyn TableLike, key: &str, item: &Item) {
    let mut item = item.clone();
    if let (Some(old), Some(new)) = (table.get(key).and_then(Item::as_value), item.as_value_mut()) {
        *new.decor_mut() = old.decor().clone();
    }
    match table.get_mut(key) {
        Some(slot) => *slot = item,
        None => drop(table.insert(key, item)),
    }
}

#[cfg(feature = "tui")]
fn apply_changes(
    target: &mut dyn TableLike,
    before: &toml::Table,
    after: &toml::Table,
    items: &dyn TableLike,
) {
    for key in before.keys().filter(|key| !after.contains_key(*key)) {
        target.remove(key);
    }
    for (key, value) in after {
        let Some(item) = items.get(key).filter(|_| before.get(key) != Some(value)) else {
            continue;
        };
        if let (Some(toml::Value::Table(old)), toml::Value::Table(new)) = (before.get(key), value) {
            if target.get(key).is_none() {
                target.insert(key, toml_edit::table());
            }
            if let (Some(target), Some(item)) = (
                target.get_mut(key).and_then(Item::as_table_like_mut),
                item.as_table_like(),
            ) {
                apply_changes(target, old, new, item);
                continue;
            }
        }
        // Rules switched on or off in place keep their comments.
        if let (Some(toml::Value::Array(old)), toml::Value::Array(new)) = (before.get(key), value) {
            if let (Some(target), Some(item)) = (
                target.get_mut(key).and_then(Item::as_array_of_tables_mut),
                item.as_array_of_tables(),
            ) {
                if old.len() == new.len() && old.len() == target.len() {
                    for (((target, old), new), item) in
                        target.iter_mut().zip(old).zip(new).zip(item)
                    {
                        if let (Some(old), Some(new)) = (old.as_table(), new.as_table()) {
                            apply_changes(target, old, new, item);
                        }
                    }
                    continue;
                }
            }
        }
        set_item(target, key, item);
    }
}

fn parse_schedule_days(s: &str) -> Vec<Weekday> {
    match s.trim().to_lowercase().as_str() {
        "all" | "" => Vec::new(),
        "weekdays" => vec![
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri,
        ],
        "weekends" => vec![Weekday::Sat, Weekday::Sun],
        other => other
            .split(',')
            .filter_map(|d| {
                let day = d.trim().to_lowercase();
                match day.as_str() {
                    "mon" => Some(Weekday::Mon),
                    "tue" => Some(Weekday::Tue),
                    "wed" => Some(Weekday::Wed),
                    "thu" => Some(Weekday::Thu),
                    "fri" => Some(Weekday::Fri),
                    "sat" => Some(Weekday::Sat),
                    "sun" => Some(Weekday::Sun),
                    _ => {
                        tracing::warn!("Unrecognized schedule day '{}', ignoring", d.trim());
                        None
                    }
                }
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "tui")]
    const FILE: &str = r#"# my settings
[engine] # tuned
max_peers = 10   # slow router

[[schedule.rules]]
# office hours
start_hour = 9
end_hour = 17
days = "weekdays"
download_limit = "2M"
"#;

    #[cfg(feature = "tui")]
    fn file() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, FILE).unwrap();
        (dir, path)
    }

    #[test]
    #[cfg(feature = "tui")]
    fn saving_writes_only_what_changed() {
        let (_dir, path) = file();
        let mut before = CliConfig::load(Some(&path)).unwrap();
        // This run only: from the command line and the environment
        before.engine.accept_invalid_certs = true;
        before.engine.proxy_url = Some("http://user:secret@proxy:8080".into());
        let mut after = before.clone();
        after.engine.max_peers = 20;
        after.tui.theme = "light".into();
        after.schedule.rules[0].enabled = false;
        CliConfig::save_changes(Some(&path), &before, &after).unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            FILE.replace("max_peers = 10 ", "max_peers = 20 ").replace(
                "download_limit = \"2M\"\n",
                "download_limit = \"2M\"\nenabled = false\n"
            ) + "\n[tui]\ntheme = \"light\"\n"
        );

        // Clearing an optional value removes its line.
        let mut limited = after.clone();
        limited.engine.global_download_limit = Some(5);
        CliConfig::save_changes(Some(&path), &after, &limited).unwrap();
        assert_eq!(
            CliConfig::load(Some(&path))
                .unwrap()
                .engine
                .global_download_limit,
            Some(5)
        );
        CliConfig::save_changes(Some(&path), &limited, &after).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);

        // Saving nothing changes nothing.
        CliConfig::save_changes(Some(&path), &after, &after).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    #[cfg(feature = "tui")]
    fn a_changed_number_of_rules_replaces_the_list() {
        let (_dir, path) = file();
        let before = CliConfig::load(Some(&path)).unwrap();
        let mut after = before.clone();
        after.schedule.rules.push(after.schedule.rules[0].clone());
        after.schedule.rules[1].days = "sat".into();
        CliConfig::save_changes(Some(&path), &before, &after).unwrap();
        let saved = CliConfig::load(Some(&path)).unwrap();
        assert_eq!(saved.schedule.rules.len(), 2);
        assert_eq!(saved.schedule.rules[1].days, "sat");
        assert_eq!(saved.engine.max_peers, 10);
    }

    #[test]
    fn paths_are_resolved_without_touching_absolute_ones() {
        let home = dirs::home_dir().unwrap();
        let mut config = CliConfig::default();
        config.general.download_dir = "~/Downloads".into();
        config.general.database_path = "~/gosh.db".into();
        config.general.log_file = Some("~/gosh.log".into());
        config.resolve_paths().unwrap();
        assert_eq!(config.general.download_dir, home.join("Downloads"));
        assert_eq!(config.general.database_path, home.join("gosh.db"));
        assert_eq!(config.general.log_file, Some(home.join("gosh.log")));
        let resolved = config.general.download_dir.clone();
        config.resolve_paths().unwrap();
        assert_eq!(config.general.download_dir, resolved);
    }
}
