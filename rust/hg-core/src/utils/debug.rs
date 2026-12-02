//! Utils for debugging hg-core

use std::path::Path;
use std::time::Duration;
use std::time::Instant;

use crate::config::Config;

/// The file [`wait_for_file`] was waiting for did not appear in time.
#[derive(Debug)]
pub struct WaitForFileTimeout {
    /// How long we waited, in seconds, once scaled to the test environment.
    pub waited_seconds: u64,
}

/// Wait for `path` to appear on disk, up to `timeout_seconds` seconds.
/// Note that the timeout may be higher because we scale it if global
/// `run-tests` timeouts are raised to prevent flakiness on slower hardware.
///
/// This is the counterpart of `mercurial.testing.wait_file` in Python. Use it
/// when the file to wait for does not come from a `devel.sync.<name>` config
/// option, otherwise see [`debug_wait_for_file`].
///
/// Useful for testing race conditions.
pub fn wait_for_file(
    path: &Path,
    timeout_seconds: u64,
) -> Result<(), WaitForFileTimeout> {
    // If the test timeout have been extended, scale the timer relative
    // to the normal timing.
    let global_timeout_perc: u64 = std::env::var("HGTEST_TIMEOUT_PERCENTAGE")
        .map(|t| t.parse())
        .unwrap_or(Ok(100))
        .unwrap();
    let timeout_seconds = (timeout_seconds * global_timeout_perc) / 100;
    let timeout = Duration::from_secs(timeout_seconds);

    let start = Instant::now();
    while start.elapsed() < timeout {
        if path.exists() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err(WaitForFileTimeout { waited_seconds: timeout_seconds })
}

/// Write the file path given by the config option `devel.<config_option>` with
/// the suffix `.waiting`, then wait for the file path given by the
/// config option `devel.<config_option>` to appear on disk
/// up to `devel.<config_option>-timeout` seconds.
/// Note that the timeout may be higher because we scale it if global
/// `run-tests` timeouts are raised to prevent flakiness on slower hardware.
///
/// Useful for testing race conditions.
pub fn debug_wait_for_file(
    config: &Config,
    config_option: &str,
) -> Result<(), String> {
    let path_opt = format!("sync.{config_option}");
    let file_path = match config.get_str(b"devel", path_opt.as_bytes()).ok() {
        Some(Some(file_path)) => file_path,
        _ => return Ok(()),
    };

    // TODO make it so `configitems` is shared between Rust and Python so that
    // defaults work out of the box, etc.
    let default_timeout = 2;
    let timeout_opt = format!("sync.{config_option}-timeout");
    let timeout_seconds = match config.get_u32(b"devel", timeout_opt.as_bytes())
    {
        Ok(Some(timeout)) => timeout,
        _ => default_timeout,
    };
    let timeout_seconds = timeout_seconds as u64;

    tracing::debug!(
        "Config option `{config_option}` found, \
             waiting for file `{file_path}` to be created"
    );
    std::fs::File::create(format!("{file_path}.waiting")).ok();
    match wait_for_file(Path::new(file_path), timeout_seconds) {
        Ok(()) => {
            tracing::debug!("File `{file_path}` was created");
            Ok(())
        }
        Err(WaitForFileTimeout { waited_seconds }) => {
            let msg = format!(
                "File `{file_path}` set by `{config_option}` was not found \
                within the allocated {waited_seconds} seconds timeout"
            );
            Err(msg)
        }
    }
}

pub fn debug_wait_for_file_or_print(config: &Config, config_option: &str) {
    if let Err(e) = debug_wait_for_file(config, config_option) {
        eprintln!("{e}");
    };
}
