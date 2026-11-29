//! A `cargo` that cannot run, for a story about what ritual does when the
//! Cargo it would ask is not able to answer.
//!
//! The case this stands in for is a `cargo` on `PATH` that is a toolchain
//! manager's shim with no toolchain set for the directory: every call exits
//! unsuccessfully with the shim's own error and Cargo never runs. The stub is
//! a shell script that does the same, printing one line of its own on
//! stderr, [`CargoThatCannotRun::SAYS`], and exiting 1, and it is the `cargo`
//! a binary finds when [`CargoThatCannotRun::run`] runs it.

use std::path::Path;
use std::process::Command;

use super::process::{isolated_binary, run_to_completion};
use super::{Outcome, ResultContext, RunOutput, TempDir, failure};

/// A directory holding one executable file, `cargo`, that exits 1 without
/// running anything. It removes itself on drop, as [`TempDir`] does.
pub(crate) struct CargoThatCannotRun {
    directory: TempDir,
}

impl CargoThatCannotRun {
    /// The one line the stub prints on stderr, after `error: `: what a story
    /// looks for in ritual's report, to know the failure it names is this
    /// `cargo`'s own.
    pub(crate) const SAYS: &'static str = "stub cargo: no toolchain is set for this directory";

    /// Writes the stub into a fresh temporary directory named after
    /// `prefix`, kept apart from the directory a story runs ritual in, so a
    /// story can say that directory's tree is untouched without the stub in
    /// it.
    ///
    /// The script is written by a `sh` of its own rather than by this
    /// process. Stories run in parallel threads, and a process another thread
    /// forks while this one holds the script open for writing keeps it open
    /// until that process execs, so running the script soon after can fail
    /// with "text file busy". Written by a child, the file is never open in
    /// this process for another thread's fork to inherit.
    pub(crate) fn new(prefix: &str) -> Outcome<Self> {
        let directory = TempDir::new(&format!("{prefix}-stub-cargo"))?;
        let script = directory.path().join("cargo");
        let body = format!("#!/bin/sh\necho 'error: {}' >&2\nexit 1\n", Self::SAYS);
        let written = Command::new("/bin/sh")
            .args([
                "-c",
                "printf '%s' \"$2\" > \"$1\" && chmod 755 \"$1\"",
                "sh",
            ])
            .arg(&script)
            .arg(&body)
            .status()
            .context(&format!("starting the sh that writes {}", script.display()))?;
        if !written.success() {
            return failure(format!(
                "writing {} failed: the sh that wrote it exited with {written}",
                script.display()
            ));
        }
        Ok(Self { directory })
    }

    /// The directory the stub is in, which [`Self::run`] puts first on
    /// `PATH`.
    pub(crate) fn directory(&self) -> &Path {
        self.directory.path()
    }

    /// Runs `binary` directly with `arguments` in `current_dir`, as
    /// [`run_binary`](super::run_binary) does, with this stub as the `cargo`
    /// it finds: first on its `PATH`, and with `CARGO` removed.
    ///
    /// `cargo test` sets `CARGO` for this process, and a ritual binary runs
    /// the cargo it names before any on `PATH`, so with it left in place the
    /// binary would never reach the stub. A person running an installed binary
    /// from a shell has no `CARGO` set either, so this is how ritual meets the
    /// `cargo` on their `PATH`.
    // KS-DISTINCT-ARGS: the same three parameters, in the same order, as
    // `run_binary`, which every story calls and which a story swaps for this
    // when it needs the stub; an order of this method's own would be the swap.
    pub(crate) fn run(
        &self,
        binary: &Path,
        current_dir: &Path,
        arguments: &[&str],
    ) -> Outcome<RunOutput> {
        let inherited = std::env::var_os("PATH").unwrap_or_default();
        let search_path = std::env::join_paths(
            std::iter::once(self.directory().to_path_buf())
                .chain(std::env::split_paths(&inherited)),
        )
        .context("joining the stub cargo's directory onto PATH failed")?;
        let mut command = isolated_binary(binary, current_dir, arguments);
        command.env("PATH", search_path).env_remove("CARGO");
        run_to_completion(&mut command, &binary.display().to_string())
    }
}
