use anyhow::{Context, Result};
use clap::{CommandFactory, Parser};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

#[macro_use]
mod out;

mod app;
mod cli;
mod commands;
mod config;
mod direct;
mod format;
mod input;
mod interrupt;
mod monitor;
mod output;
#[cfg(feature = "tui")]
mod tui;
mod util;

use cli::{Cli, Commands};

#[tokio::main]
async fn main() {
    let code = match run().await {
        Ok(code) => code,
        Err(e) => {
            format::print_error(&format!("{e:#}"));
            1
        }
    };
    let code = match out::finish() {
        Some(e) if code == 0 => {
            format::print_error(&format!("Failed to write the output: {e}"));
            1
        }
        _ => code,
    };
    std::process::exit(code);
}

async fn run() -> Result<i32> {
    // Parse CLI arguments
    let mut cli = Cli::parse();
    out::set_quiet(cli.quiet);

    // Initialize color output
    format::init_color(match cli.color {
        cli::ColorChoice::Auto => None,
        cli::ColorChoice::Always => Some(true),
        cli::ColorChoice::Never => Some(false),
    });

    // Handle completions early (no engine needed)
    if let Some(Commands::Completions(ref args)) = cli.command {
        let mut script = Vec::new();
        clap_complete::generate(args.shell, &mut Cli::command(), "gosh", &mut script);
        out::write_stdout(&script);
        return Ok(0);
    }

    // These two need neither a working configuration nor the storage.
    match cli.command.take() {
        Some(Commands::Config(args)) => {
            commands::config::execute(args, cli.config.as_deref(), || effective_config(&cli))?;
            return Ok(0);
        }
        Some(Commands::Info(args)) => {
            commands::info::execute(args, cli.output).await?;
            return Ok(0);
        }
        other => cli.command = other,
    }

    let config = load_runtime_config(&cli)?;
    let interactive = cfg!(feature = "tui") && cli.command.is_none() && cli.urls.is_empty();
    setup_logging(cli.verbose, cli.quiet, &config, interactive)?;

    if let Some(path) = cli.config.as_deref().filter(|path| !path.exists()) {
        format::print_warning(&format!(
            "Config file {} does not exist; using the defaults",
            path.display()
        ));
    }
    if cli.insecure {
        format::print_warning("TLS certificate verification disabled");
    }

    // Route to appropriate handler
    if let Some(cmd) = cli.command {
        // Subcommand provided - run it
        run_command(cmd, config, cli.output).await
    } else if !cli.urls.is_empty() {
        // URLs provided without subcommand - direct download mode
        let args = cli::AddArgs {
            urls: cli.urls,
            input_file: None,
            wait: true,
            priority: cli::Priority::Normal,
            content_disposition: cli.content_disposition,
            dir: cli.dir,
            out: cli.out,
            headers: cli.headers,
            user_agent: cli.user_agent,
            referer: cli.referer,
            cookies: cli.cookies,
            checksum: cli.checksum,
            alt_urls: cli.alt_urls,
            max_connections: cli.max_connections,
            max_speed: cli.max_speed,
            sequential: cli.sequential,
            select_files: cli.select_files,
            seed_ratio: cli.seed_ratio,
        };
        direct::execute(args, config).await
    } else {
        // No URLs and no subcommand - launch TUI
        #[cfg(feature = "tui")]
        {
            use std::io::IsTerminal;
            if !std::io::stdout().is_terminal() {
                anyhow::bail!(
                    "The interactive interface needs a terminal. To download without it, pass a URL (see gosh --help)"
                );
            }
            run_tui(config, cli.config).await?;
            Ok(0)
        }
        #[cfg(not(feature = "tui"))]
        {
            format::print_error("TUI not available. Pass URLs to download directly.");
            Ok(1)
        }
    }
}

fn load_runtime_config(cli: &Cli) -> Result<config::CliConfig> {
    let config = effective_config(cli)?;
    config.validate().with_context(|| {
        let path = cli.config.clone();
        let path = path.unwrap_or_else(config::CliConfig::default_path);
        format!(
            "Invalid configuration (file: {}; 'gosh config set' can correct it)",
            path.display()
        )
    })?;
    Ok(config)
}

/// The config file with this run's environment and options on top.
fn effective_config(cli: &Cli) -> Result<config::CliConfig> {
    let mut config = config::CliConfig::load(cli.config.as_deref())?;
    config.apply_env_overrides();
    apply_cli_overrides(&mut config, cli);
    config.resolve_paths()?;
    Ok(config)
}

fn apply_cli_overrides(config: &mut config::CliConfig, cli: &Cli) {
    if cli.no_dht {
        config.engine.enable_dht = false;
    }
    if cli.no_pex {
        config.engine.enable_pex = false;
    }
    if cli.no_lpd {
        config.engine.enable_lpd = false;
    }
    if let Some(n) = cli.max_peers {
        config.engine.max_peers = n;
    }
    if let Some(r) = cli.max_retries {
        config.engine.max_retries = r;
    }
    if let Some(ref proxy) = cli.proxy {
        config.engine.proxy_url = Some(proxy.clone());
    }
    if cli.insecure {
        config.engine.accept_invalid_certs = true;
    }
    if let Some(policy) = cli.on_conflict {
        config.general.file_conflict = policy.to_config();
    }
}

fn setup_logging(
    verbose: u8,
    quiet: bool,
    config: &config::CliConfig,
    interactive: bool,
) -> Result<()> {
    let level = if quiet {
        "error"
    } else {
        match verbose {
            0 => &config.general.log_level,
            1 => "info",
            2 => "debug",
            _ => "trace",
        }
    };

    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(level));

    let writer = if let Some(path) = &config.general.log_file {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        tracing_subscriber::fmt::writer::BoxMakeWriter::new(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?,
        )
    } else if interactive {
        tracing_subscriber::fmt::writer::BoxMakeWriter::new(std::io::sink)
    } else {
        tracing_subscriber::fmt::writer::BoxMakeWriter::new(std::io::stderr)
    };
    tracing_subscriber::registry()
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_target(false)
                .with_ansi(
                    !interactive && config.general.log_file.is_none() && format::color_enabled(),
                )
                .with_writer(writer),
        )
        .init();

    Ok(())
}

async fn run_command(
    cmd: Commands,
    config: config::CliConfig,
    output_format: cli::OutputFormat,
) -> Result<i32> {
    let app = app::App::new(config).await?;

    let result = match cmd {
        Commands::Add(args) => commands::add::execute(*args, &app, output_format).await,
        Commands::List(args) => commands::list::execute(args, &app, output_format)
            .await
            .map(|()| 0),
        Commands::Status(args) => commands::status::execute(args, &app, output_format)
            .await
            .map(|()| 0),
        Commands::Pause(args) => commands::pause::execute(args, &app, output_format).await,
        Commands::Resume(args) => commands::resume::execute(args, &app, output_format).await,
        Commands::Cancel(args) => commands::cancel::execute(args, &app, output_format).await,
        Commands::PauseAll => commands::batch::pause_all(&app, output_format).await,
        Commands::ResumeAll => commands::batch::resume_all(&app, output_format).await,
        Commands::CancelAll(args) => commands::batch::cancel_all(args, &app, output_format).await,
        Commands::Mirror(args) => commands::mirror::execute(*args, &app, output_format).await,
        Commands::Priority(args) => commands::priority::execute(args, &app, output_format)
            .await
            .map(|()| 0),
        Commands::Limit(args) => commands::priority::limit(args, &app, output_format)
            .await
            .map(|()| 0),
        Commands::Verify(args) => commands::verify::verify(args, &app, output_format).await,
        Commands::Repair(args) => commands::verify::repair(args, &app, output_format).await,
        Commands::Stats => commands::stats::execute(&app, output_format)
            .await
            .map(|()| 0),
        // Handled before the engine is started
        Commands::Info(_) | Commands::Config(_) | Commands::Completions(_) => Ok(0),
    };

    // Always shut the engine down cleanly, even if the command failed
    if let Err(e) = app.shutdown().await {
        tracing::warn!("Engine shutdown error: {e:#}");
    }

    result
}

#[cfg(feature = "tui")]
async fn run_tui(config: config::CliConfig, config_path: Option<std::path::PathBuf>) -> Result<()> {
    let mut tui_app = tui::TuiApp::new(config, config_path).await?;
    tui_app.run().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, OnceLock};
    use tempfile::TempDir;

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(())).lock().unwrap()
    }

    #[test]
    fn runtime_config_applies_env_and_cli_overrides_before_validation() {
        let _guard = env_lock();
        let tempdir = TempDir::new().unwrap();
        let config_path = tempdir.path().join("config.toml");
        std::fs::write(&config_path, "[engine]\nmax_peers = 5\n").unwrap();

        unsafe {
            std::env::set_var("HTTPS_PROXY", "http://env-proxy:8080");
        }

        let cli = Cli::try_parse_from([
            "gosh",
            "--config",
            config_path.to_str().unwrap(),
            "--proxy",
            "http://cli-proxy:8080",
            "--max-retries",
            "9",
            "--max-peers",
            "7",
            "--no-dht",
            "--no-pex",
            "--no-lpd",
            "--color",
            "never",
            "completions",
            "bash",
        ])
        .unwrap();

        let config = load_runtime_config(&cli).unwrap();

        assert_eq!(
            config.engine.proxy_url.as_deref(),
            Some("http://cli-proxy:8080")
        );
        assert_eq!(config.engine.max_retries, 9);
        assert_eq!(config.engine.max_peers, 7);
        assert!(!config.engine.enable_dht);
        assert!(!config.engine.enable_pex);
        assert!(!config.engine.enable_lpd);

        unsafe {
            std::env::remove_var("HTTPS_PROXY");
        }
    }

    #[test]
    fn runtime_config_rejects_invalid_cli_override_values() {
        let cli = Cli::try_parse_from([
            "gosh",
            "--max-peers",
            "0",
            "--color",
            "never",
            "completions",
            "bash",
        ])
        .unwrap();

        let err = load_runtime_config(&cli).unwrap_err();
        assert!(format!("{err:#}").contains("engine.max_peers must be at least 1"));
    }
}
