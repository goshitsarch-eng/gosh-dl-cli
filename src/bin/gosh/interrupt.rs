//! Ctrl+C and SIGTERM for commands that run in the foreground.

use crate::util::exit_codes;

/// Listens from the moment it is created until it is dropped. Creating a new
/// listener per loop iteration, as the commands used to, loses a signal that
/// arrives between two iterations.
///
/// SIGHUP is deliberately left alone: handling it would undo `nohup`.
pub struct Interrupt {
    #[cfg(unix)]
    int: tokio::signal::unix::Signal,
    #[cfg(unix)]
    term: tokio::signal::unix::Signal,
    #[cfg(windows)]
    int: tokio::signal::windows::CtrlC,
}

impl Interrupt {
    #[cfg(unix)]
    pub fn listen() -> std::io::Result<Self> {
        use tokio::signal::unix::{signal, SignalKind};
        Ok(Self {
            int: signal(SignalKind::interrupt())?,
            term: signal(SignalKind::terminate())?,
        })
    }

    #[cfg(windows)]
    pub fn listen() -> std::io::Result<Self> {
        Ok(Self {
            int: tokio::signal::windows::ctrl_c()?,
        })
    }

    /// Wait for a request to stop; returns the exit code that reports it.
    pub async fn recv(&mut self) -> i32 {
        #[cfg(unix)]
        return tokio::select! {
            _ = self.int.recv() => exit_codes::INTERRUPTED,
            _ = self.term.recv() => exit_codes::TERMINATED,
        };
        #[cfg(windows)]
        {
            self.int.recv().await;
            exit_codes::INTERRUPTED
        }
    }

    /// After the first request, saving the state takes a moment. A second
    /// Ctrl+C means "now".
    pub fn exit_on_next(mut self) {
        tokio::spawn(async move {
            let code = self.recv().await;
            std::process::exit(code);
        });
    }
}
