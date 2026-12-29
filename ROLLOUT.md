# gosh-dl-cli 0.8.0 rollout audit

Baseline: CLI 0.7.0 at `389d92d`, using gosh-dl 0.7.0. This update uses the
published gosh-dl 0.8.0 engine and fixes what an audit of the CLI found:
interruption and resume, scripting, configuration, and untrusted text. The
minimum Rust version stays 1.89.

## Engine features now exposed

| Engine 0.8.0 | CLI | TUI |
| --- | --- | --- |
| Speed limits of a saved or running download | `gosh limit` | -- |
| Prefer the server's file name | `--content-disposition` | -- |
| Headers for other hosts of a recursive job | `--share-headers` | -- |
| Place in the queue | -- | Details panel |
| Same torrent only once | Continues the saved entry | Error message |
| SOCKS proxies, `Retry-After`, proxied trackers and web seeds | Automatic | Automatic |

## Defects addressed

| Area | Observed failure in 0.7.0 | Resolution |
| --- | --- | --- |
| Resume | Repeating an interrupted command started a second download next to the saved one. | The same URL with the same options continues it, unless another process may be running it. |
| Signals | SIGTERM ended the process without saving, and left the terminal in raw mode when the TUI was open. Ctrl+C could be missed between two events. | One listener for the whole wait; exit code 143; the terminal is restored. |
| Failures | Reasons were only shown in the progress bar, and not at all without a terminal. | Every failure is named on stderr, for mirrors up to 20. |
| ID matching | An empty ID matched the only saved download, also for `cancel --delete`. | Refused; duplicate IDs are merged. |
| Questions | An unanswered `cancel` exited with 0. | Exit code 1; the question is on stderr. |
| Checksums | A checksum that can never match was found out after the download; with several downloads it failed all but one. | Checked before anything starts; refused where it cannot apply. |
| Secrets | Saving a TUI setting wrote this run's proxy (with its password) and `--insecure` to the config file. | Only edited keys are written. |
| Configuration | `config set` rewrote the file with every default, lost comments, and refused a file with an invalid value. | In-place edit of one key. |
| Paths | A relative directory was stored as given; `~` was not expanded. | Stored as an absolute path. |
| Terminal | Names from servers and torrents could contain control sequences and bidirectional marks. | Replaced in all output. |
| Pipes | `gosh list \| head` could end in a panic. Color codes ended up in log files. | A closed pipe ends output; color needs a terminal. |
| Proxy | An empty proxy variable made every command fail. | Counts as not set. |
| Dependencies | Known vulnerabilities in `serde_json`, `serde_bencode` and `curve25519-dalek`; five yanked versions. | Updated in `Cargo.lock`. |

## Validation

- 107 unit tests (one of them the screenshot generator, ignored by default), 40
  CLI tests, and 26 tests in `tests/robustness.rs`; without the `tui` feature 68
  unit tests and the same CLI tests. All HTTP fixtures run on loopback.
- The tests in `tests/robustness.rs` were run against the 0.7.0 binary: 25 of 26
  fail there. The other one guards behaviour that was already right.
- The TUI was started, quit, and stopped with SIGTERM in a real pseudo-terminal
  to check that the terminal is restored.
- `cargo fmt --check`, Clippy with `-D warnings` with and without the `tui`
  feature, `cargo check` on Rust 1.89, `cargo package`, and `cargo deny check
  advisories`: no vulnerabilities and no yanked versions. The "unmaintained"
  notice for `chrono` (RUSTSEC-2026-0543) remains; no replacement version exists.
- The documentation in `docs/` was rendered with the Docs7 preview; its pages,
  links, options, defaults, and most of its commands were checked against the
  program.

## Remaining scope

- There is no daemon, RPC, or inter-process coordination beyond the warning about
  shared storage. Separate commands do not control a running TUI.
- `NO_PROXY` is not supported: the engine uses one proxy for every URL.
- `gosh limit` sets both directions at once; one that is left out becomes
  unlimited.
- Config files saved by 0.7.0 keep the defaults of 0.7.0 until those lines are
  deleted.
- The engine reports no per-connection, per-segment or per-piece telemetry, and
  no list of connected peers, so the details panel shows totals. The torrent
  piece figure is derived from completed bytes and marked with `≈`.
- A whole mirror cannot be verified in one step; verify its files one at a time
  with `gosh verify <ID>`.
- Schedule rules are toggled in the TUI but added and edited in the config file.
- The conflict policy applies to HTTP downloads.
- Visual list reordering does not change engine priority (use `gosh priority`).
- Publishing to crates.io is a manual `cargo publish`; the release workflow only
  creates the GitHub release.
- Engine limitations are documented in the
  [gosh-dl rollout audit](https://github.com/goshitsarch-eng/gosh-dl/blob/v0.8.0/ROLLOUT.md).
