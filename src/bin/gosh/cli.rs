use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "gosh")]
#[command(
    author,
    version,
    about = "Fast download manager with HTTP and BitTorrent support"
)]
#[command(propagate_version = true)]
#[command(
    after_help = "Run 'gosh' without arguments to start the interactive TUI.\n\
    Or pass URLs directly: gosh https://example.com/file.zip"
)]
pub struct Cli {
    /// Config file path (default: ~/.config/gosh-dl/config.toml)
    #[arg(short, long, global = true, env = "GOSH_CONFIG")]
    pub config: Option<PathBuf>,

    /// Increase logging verbosity (-v, -vv, -vvv)
    #[arg(short, long, action = clap::ArgAction::Count, global = true)]
    pub verbose: u8,

    /// Print only errors and requested data: no progress, notices or confirmations
    #[arg(short, long, global = true)]
    pub quiet: bool,

    /// Output format for commands
    #[arg(long, value_enum, default_value = "table", global = true)]
    pub output: OutputFormat,

    /// Output directory for direct downloads
    #[arg(short = 'd', long, global = true)]
    pub dir: Option<PathBuf>,

    /// Output filename (only for single direct downloads)
    #[arg(short = 'o', long)]
    pub out: Option<String>,

    /// Custom headers for direct downloads (format: "Name: Value")
    #[arg(short = 'H', long = "header", value_name = "HEADER")]
    pub headers: Vec<String>,

    /// User agent string for direct downloads
    #[arg(long)]
    pub user_agent: Option<String>,

    /// Referer URL for direct downloads
    #[arg(long)]
    pub referer: Option<String>,

    /// Cookies for direct downloads (format: "name=value")
    #[arg(long = "cookie")]
    pub cookies: Vec<String>,

    /// Expected checksum, "md5:HASH" or "sha256:HASH" (single HTTP download only)
    #[arg(long)]
    pub checksum: Option<String>,

    /// Save under the name the server suggests (Content-Disposition), if any
    #[arg(long)]
    pub content_disposition: bool,

    /// Alternative URL serving the same file (repeatable; single HTTP download only)
    #[arg(long = "alt-url", value_name = "URL")]
    pub alt_urls: Vec<String>,

    /// Maximum connections per download
    #[arg(short = 'x', long)]
    pub max_connections: Option<usize>,

    /// Maximum download speed (bytes per second, or with a suffix: 500K, 1.5M)
    #[arg(long)]
    pub max_speed: Option<String>,

    /// Sequential download mode (for torrents)
    #[arg(long)]
    pub sequential: bool,

    /// Select specific files (for torrents, comma-separated indices)
    #[arg(long)]
    pub select_files: Option<String>,

    /// Seed ratio limit (for torrents)
    #[arg(long)]
    pub seed_ratio: Option<f64>,

    /// Disable DHT for BitTorrent
    #[arg(long)]
    pub no_dht: bool,

    /// Disable Peer Exchange for BitTorrent
    #[arg(long)]
    pub no_pex: bool,

    /// Disable Local Peer Discovery for BitTorrent
    #[arg(long)]
    pub no_lpd: bool,

    /// Maximum peers per torrent
    #[arg(long)]
    pub max_peers: Option<usize>,

    /// Accept invalid TLS certificates (DANGER)
    #[arg(short = 'k', long, hide = true)]
    pub insecure: bool,

    /// Retries after a failed HTTP attempt (0 = try once)
    #[arg(long, global = true)]
    pub max_retries: Option<usize>,

    /// What to do when a finished HTTP download's name is already taken
    #[arg(long, value_enum, global = true, value_name = "POLICY")]
    pub on_conflict: Option<ConflictChoice>,

    /// Proxy URL (http://, https://, socks5://)
    #[arg(long, global = true)]
    pub proxy: Option<String>,

    /// Color output control
    #[arg(long, value_enum, default_value = "auto", global = true)]
    pub color: ColorChoice,

    /// URLs to download directly (without entering TUI)
    #[arg(value_name = "URL")]
    pub urls: Vec<String>,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Save a download paused, or download now with --wait
    Add(Box<AddArgs>),

    /// List all downloads
    List(ListArgs),

    /// Show detailed status of a download
    Status(StatusArgs),

    /// Pause one or more downloads
    Pause(PauseArgs),

    /// Resume downloads in the foreground until completion
    Resume(ResumeArgs),

    /// Cancel and optionally delete one or more downloads
    Cancel(CancelArgs),

    /// Pause all active and queued downloads
    PauseAll,

    /// Resume all paused downloads in the foreground
    ResumeAll,

    /// Cancel all downloads
    CancelAll(CancelAllArgs),

    /// Recursively mirror an HTTP/HTTPS directory listing
    Mirror(Box<MirrorArgs>),

    /// Set download priority
    Priority(PriorityArgs),

    /// Set a download's own speed limits
    Limit(LimitArgs),

    /// Check a download's data on disk
    Verify(VerifyArgs),

    /// Check a download's data and fetch whatever is missing or corrupt again
    Repair(VerifyArgs),

    /// Show global download/upload statistics
    Stats,

    /// Parse and show torrent file information
    Info(InfoArgs),

    /// Manage configuration
    Config(ConfigArgs),

    /// Generate shell completions
    Completions(CompletionsArgs),
}

#[derive(Args)]
pub struct AddArgs {
    /// URL, magnet link, torrent file or Metalink (.meta4) file path
    /// Can be specified multiple times, or use '-' to read from stdin
    #[arg(required_unless_present = "input_file")]
    pub urls: Vec<String>,

    /// Read URLs from file (one per line)
    #[arg(short = 'i', long)]
    pub input_file: Option<PathBuf>,

    /// Output directory
    #[arg(short = 'd', long)]
    pub dir: Option<PathBuf>,

    /// Output filename (only for single downloads)
    #[arg(short = 'o', long)]
    pub out: Option<String>,

    /// Download priority
    #[arg(short = 'p', long, value_enum, default_value = "normal")]
    pub priority: Priority,

    /// Wait for download to complete (show progress)
    #[arg(short = 'w', long)]
    pub wait: bool,

    /// Custom headers (format: "Name: Value")
    #[arg(short = 'H', long = "header", value_name = "HEADER")]
    pub headers: Vec<String>,

    /// User agent string
    #[arg(long)]
    pub user_agent: Option<String>,

    /// Referer URL
    #[arg(long)]
    pub referer: Option<String>,

    /// Cookies (format: "name=value")
    #[arg(long = "cookie")]
    pub cookies: Vec<String>,

    /// Expected checksum, "md5:HASH" or "sha256:HASH" (single HTTP download only)
    #[arg(long)]
    pub checksum: Option<String>,

    /// Save under the name the server suggests (Content-Disposition), if any
    #[arg(long)]
    pub content_disposition: bool,

    /// Alternative URL serving the same file (repeatable; single HTTP download only)
    #[arg(long = "alt-url", value_name = "URL")]
    pub alt_urls: Vec<String>,

    /// Maximum connections per download
    #[arg(short = 'x', long)]
    pub max_connections: Option<usize>,

    /// Maximum download speed (bytes per second, or with a suffix: 500K, 1.5M)
    #[arg(long)]
    pub max_speed: Option<String>,

    /// Sequential download mode (for torrents - download in order)
    #[arg(long)]
    pub sequential: bool,

    /// Select specific files (for torrents, comma-separated indices starting from 0)
    #[arg(long)]
    pub select_files: Option<String>,

    /// Seed ratio limit (for torrents, e.g., 1.0 = upload same amount as downloaded)
    #[arg(long)]
    pub seed_ratio: Option<f64>,
}

#[derive(Args)]
pub struct ListArgs {
    /// Filter by state
    #[arg(short = 's', long, value_enum)]
    pub state: Option<StateFilter>,

    /// Show only download IDs (useful for scripting)
    #[arg(long)]
    pub ids_only: bool,
}

#[derive(Args)]
pub struct StatusArgs {
    /// Download ID (full UUID or short GID)
    pub id: String,

    /// Show peer information (for torrents)
    #[arg(long)]
    pub peers: bool,

    /// Show file list (for torrents)
    #[arg(long)]
    pub files: bool,
}

#[derive(Args)]
pub struct PauseArgs {
    /// Download IDs to pause (use 'all' to pause all active downloads)
    #[arg(required = true)]
    pub ids: Vec<String>,
}

#[derive(Args)]
pub struct ResumeArgs {
    /// Download IDs to resume (use 'all' to resume all paused downloads)
    #[arg(required = true)]
    pub ids: Vec<String>,
}

#[derive(Args)]
pub struct CancelArgs {
    /// Download IDs to cancel
    #[arg(required = true)]
    pub ids: Vec<String>,

    /// Also delete downloaded files
    #[arg(long)]
    pub delete: bool,

    /// Skip confirmation prompt
    #[arg(short = 'y', long)]
    pub yes: bool,
}

#[derive(Args)]
#[command(group(clap::ArgGroup::new("limits").required(true).multiple(true).args(["down", "up"])))]
pub struct LimitArgs {
    /// Download ID (full UUID or short GID)
    pub id: String,

    /// Download limit, such as 500K or 1.5M ('none' lifts it)
    #[arg(long, value_name = "SPEED")]
    pub down: Option<String>,

    /// Upload limit, for torrents ('none' lifts it)
    #[arg(long, value_name = "SPEED")]
    pub up: Option<String>,
}

#[derive(Args)]
pub struct CancelAllArgs {
    /// Also delete downloaded files
    #[arg(long, alias = "delete")]
    pub delete_files: bool,

    /// Skip confirmation prompt
    #[arg(short = 'y', long)]
    pub yes: bool,
}

#[derive(Args)]
pub struct MirrorArgs {
    #[command(subcommand)]
    pub action: Option<MirrorAction>,

    /// Root URL to mirror (a directory-listing page)
    #[arg(value_name = "URL")]
    pub url: Option<String>,

    /// Output directory (root of the mirrored tree)
    #[arg(short = 'd', long)]
    pub dir: Option<PathBuf>,

    /// Maximum traversal depth
    #[arg(long, value_name = "N")]
    pub depth: Option<usize>,

    /// Allow following links to other hosts
    #[arg(long)]
    pub span_hosts: bool,

    /// Also send headers, cookies, referer and URL credentials to other hosts
    #[arg(long, requires = "span_hosts")]
    pub share_headers: bool,

    /// Restrict discovered URLs to this path prefix
    #[arg(long, value_name = "PREFIX")]
    pub prefix: Option<String>,

    /// Glob pattern a file must match to be downloaded (repeatable)
    #[arg(long = "include", value_name = "GLOB")]
    pub include: Vec<String>,

    /// Glob pattern to skip (repeatable)
    #[arg(long = "exclude", value_name = "GLOB")]
    pub exclude: Vec<String>,

    /// Flatten files into the output directory instead of preserving remote paths
    #[arg(long)]
    pub flatten: bool,

    /// Overwrite existing local files
    #[arg(long)]
    pub overwrite: bool,

    /// Abort remaining children after the first failure
    #[arg(long)]
    pub fail_fast: bool,

    /// Concurrent discovery (page-fetch) requests
    #[arg(long, value_name = "N")]
    pub discovery_concurrency: Option<usize>,

    /// Discover and list files without downloading
    #[arg(long)]
    pub dry_run: bool,

    /// Save the mirror paused for later resume (does not start a background process)
    #[arg(long = "enqueue", visible_alias = "detach", conflicts_with = "dry_run")]
    pub detach: bool,

    /// Custom headers (format: "Name: Value")
    #[arg(short = 'H', long = "header", value_name = "HEADER")]
    pub headers: Vec<String>,

    /// User agent string
    #[arg(long)]
    pub user_agent: Option<String>,

    /// Referer URL
    #[arg(long)]
    pub referer: Option<String>,

    /// Cookies (format: "name=value")
    #[arg(long = "cookie")]
    pub cookies: Vec<String>,

    /// Maximum connections per file
    #[arg(short = 'x', long)]
    pub max_connections: Option<usize>,

    /// Maximum download speed per file (bytes per second, or with a suffix: 500K, 1.5M)
    #[arg(long)]
    pub max_speed: Option<String>,
}

#[derive(Subcommand)]
pub enum MirrorAction {
    /// List tracked mirror jobs
    List,
    /// Show aggregate status of a mirror job
    Status {
        /// Mirror job ID (full UUID or unique prefix)
        id: String,
    },
    /// Cancel a mirror job's remaining downloads (keeps the job record)
    Cancel {
        /// Mirror job ID (full UUID or unique prefix)
        id: String,
        /// Also delete downloaded files
        #[arg(long)]
        delete_files: bool,
        /// Skip confirmation prompt
        #[arg(short = 'y', long)]
        yes: bool,
    },
    /// Remove a mirror job record and cancel its remaining downloads
    Remove {
        /// Mirror job ID (full UUID or unique prefix)
        id: String,
        /// Also delete downloaded files
        #[arg(long)]
        delete_files: bool,
        /// Skip confirmation prompt
        #[arg(short = 'y', long)]
        yes: bool,
    },
}

#[derive(Args)]
pub struct PriorityArgs {
    /// Download ID
    pub id: String,

    /// New priority level
    #[arg(value_enum)]
    pub priority: Priority,
}

#[derive(Args)]
pub struct VerifyArgs {
    /// Download ID (full UUID or short GID)
    pub id: String,
}

#[derive(Args)]
pub struct InfoArgs {
    /// Path to torrent file
    pub file: PathBuf,
}

#[derive(Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub action: ConfigAction,
}

#[derive(Subcommand)]
pub enum ConfigAction {
    /// Show current configuration
    Show,
    /// Show configuration file path
    Path,
    /// Set a configuration value
    Set {
        /// Configuration key (e.g., 'general.download_dir')
        key: String,
        /// New value
        value: String,
    },
    /// Get a configuration value
    Get {
        /// Configuration key
        key: String,
    },
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    /// Human-readable table format
    Table,
    /// Compact JSON
    Json,
    /// Pretty-printed JSON
    JsonPretty,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    Low,
    Normal,
    High,
    Critical,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateFilter {
    /// Active (downloading/seeding)
    Active,
    /// Waiting in queue
    Waiting,
    /// Paused
    Paused,
    /// Completed
    Completed,
    /// Failed with error
    Error,
}

#[derive(Args)]
pub struct CompletionsArgs {
    /// Shell to generate completions for
    #[arg(value_enum)]
    pub shell: clap_complete::Shell,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorChoice {
    Auto,
    Always,
    Never,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictChoice {
    /// Replace the existing file (default)
    Overwrite,
    /// Keep it and save the download as "name (1).ext"
    Rename,
    /// Keep it and fail the download, leaving the data in the .part file
    Fail,
}

impl ConflictChoice {
    pub fn to_config(self) -> crate::config::FileConflict {
        match self {
            Self::Overwrite => crate::config::FileConflict::Overwrite,
            Self::Rename => crate::config::FileConflict::Rename,
            Self::Fail => crate::config::FileConflict::Fail,
        }
    }
}

impl Priority {
    pub fn to_engine_priority(self) -> gosh_dl::DownloadPriority {
        match self {
            Priority::Low => gosh_dl::DownloadPriority::Low,
            Priority::Normal => gosh_dl::DownloadPriority::Normal,
            Priority::High => gosh_dl::DownloadPriority::High,
            Priority::Critical => gosh_dl::DownloadPriority::Critical,
        }
    }
}
