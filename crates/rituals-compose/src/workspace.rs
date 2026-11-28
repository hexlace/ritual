//! Whether a crate can be written into a directory at all, given what Cargo
//! resolves for it.
//!
//! `new` scaffolds a project that has to build on its own, and it cannot do
//! that inside another project's Cargo workspace: a member only builds as
//! part of the workspace that claims it. This module answers that one
//! question — can a crate be written here, standing alone — and renders the
//! refusal when the answer is no.
//!
//! The input is the working directory the scaffolding task was run in,
//! plus that task's own three clauses of wording — never anything a third
//! party supplies. What Cargo resolves for that directory is asked with
//! `cargo locate-project`; `rituals` carries nothing about manifests or
//! metadata by design, so this lives here rather than there.
//!
//! The same `cargo locate-project` answers two more: which directory is the
//! root of the workspace a directory is in — see [`root`] — and which
//! `Cargo.lock` a `cargo metadata` run there may write, so a task can record
//! it before that run — see [`lockfile`].
//!
//! Every question about where a directory's project is goes through one
//! crate-private function, `locate`, and Cargo has three answers to it: a
//! workspace root, no manifest at or above the directory, or a manifest it
//! cannot place in a workspace. A `cargo` that could not answer at all,
//! such as a toolchain manager's shim with no toolchain set for the
//! directory, is none of them: it is a [`Failure`] in its own words, so no
//! caller can read it as "there is no project here" without writing that
//! down.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output};

use rituals::{Failure, Outcome};

use crate::{cargo, manifest};

/// The exit status Cargo documents for every error of its own: "Cargo
/// failed to complete".
const CARGO_FAILED: i32 = 101;

/// How Cargo opens the one error that says there is no `Cargo.toml` at or
/// above the directory it was run in, followed by that directory. Seen,
/// exiting [`CARGO_FAILED`], from `cargo locate-project` with and without
/// `--workspace`, on 1.85.0, 1.94.1, 1.95.0 and 1.99.1, run in an empty
/// directory.
const NO_MANIFEST_OPENING: &str = "error: could not find `Cargo.toml` in `";

/// What follows the directory in the same error. Where a `cargo.toml` in
/// the wrong case was found on the way up, Cargo adds a clause after it,
/// naming that file; the answer is still that there is no manifest.
const NO_MANIFEST_CLOSING: &str = "` or any parent directory";

/// Where Cargo places a directory, when it ran and answered.
///
/// There is no variant for a `cargo` that could not answer: that is the
/// [`Failure`] [`locate`] returns instead, so "no project here" is only ever
/// [`Located::NoManifest`], which only Cargo's own words make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Located {
    /// The root manifest of the workspace Cargo resolves for the directory.
    Root(PathBuf),
    /// Cargo found no `Cargo.toml` at or above the directory, and said so in
    /// these words: there is no project here.
    NoManifest(String),
    /// Cargo found a manifest at or above the directory but cannot place it
    /// in a workspace, and said why in these words: a package under a root
    /// that does not list it, or a manifest it cannot parse.
    Unplaced(String),
}

/// Asks Cargo where `directory`'s workspace is, through [`cargo::command`].
///
/// # Errors
///
/// Returns a [`Failure`] when `cargo` cannot be started, and
/// `cargo locate-project failed: ` with what it printed when it ran and
/// gave none of [`Located`]'s answers.
pub(crate) fn locate(directory: &Path) -> Result<Located, Failure> {
    locate_with(&cargo::command, directory)
}

/// [`locate`], with the `cargo` it runs made by `new_cargo`, so a test can
/// stand a `cargo` that cannot run in for the real one.
///
/// Asks `cargo locate-project --workspace` first: it answers a root or "no
/// manifest" in one call, which is every answer a working Cargo gives in a
/// project or outside one. Any other failure is asked again without
/// `--workspace`, which only looks for the nearest manifest and parses
/// nothing. When that finds one, Cargo did run, and the first failure was
/// its reason for not placing the manifest in a workspace. When it does
/// not, neither call answered, and the first one's words are the failure.
fn locate_with(new_cargo: &impl Fn() -> Command, directory: &Path) -> Result<Located, Failure> {
    let workspace_words = match ask(new_cargo, directory, Scope::Workspace)? {
        Answer::Manifest(root_manifest) => {
            assert!(
                is_a_manifest_path(&root_manifest),
                "`printed_manifest` answers a manifest only for a path to a Cargo.toml"
            );
            return Ok(Located::Root(root_manifest));
        }
        Answer::NoManifest(words) => return Ok(Located::NoManifest(words)),
        Answer::Failed(words) => words,
    };
    match ask(new_cargo, directory, Scope::Package)? {
        Answer::Manifest(_unplaced_manifest) => {
            assert!(
                !workspace_words.is_empty(),
                "a failed call always says how: `answer_of` gives an empty stderr the exit status"
            );
            Ok(Located::Unplaced(workspace_words))
        }
        Answer::NoManifest(_) | Answer::Failed(_) => Err(not_answered(&workspace_words)),
    }
}

/// Which manifest one `cargo locate-project` call is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// `--workspace`: the root manifest of the directory's workspace.
    Workspace,
    /// No flag: the nearest manifest at or above the directory.
    Package,
}

/// What one `cargo locate-project` call answered.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Answer {
    /// It printed this manifest's path.
    Manifest(PathBuf),
    /// It said, in these words, that there is no `Cargo.toml` at or above the
    /// directory.
    NoManifest(String),
    /// It exited unsuccessfully any other way, and these words say how.
    Failed(String),
}

/// Runs `cargo locate-project [--workspace] --message-format plain --color
/// never` in `directory`, with the `cargo` `new_cargo` makes, and reads what
/// it answered.
///
/// `--color never` keeps Cargo's words plain whatever `CARGO_TERM_COLOR` or
/// a `term.color` setting asks for, so its no-manifest error reads the same
/// everywhere and the words a failure quotes hold no escape codes.
fn ask(
    new_cargo: &impl Fn() -> Command,
    directory: &Path,
    scope: Scope,
) -> Result<Answer, Failure> {
    let mut arguments = vec!["locate-project"];
    match scope {
        Scope::Workspace => arguments.push("--workspace"),
        Scope::Package => {}
    }
    arguments.extend(["--message-format", "plain", "--color", "never"]);

    let output = new_cargo()
        .args(&arguments)
        .current_dir(directory)
        .output()
        .map_err(|error| Failure::new("running `cargo locate-project` failed").caused_by(error))?;
    Ok(answer_of(&output))
}

/// The answer one `cargo locate-project` call's `output` stands for.
///
/// "No manifest" is told from every other failure by Cargo's own words and
/// its own exit status, and by nothing else: a `cargo` that could not run
/// exits unsuccessfully too, with words of its own, and the exit status
/// alone cannot tell the two apart, since Cargo exits [`CARGO_FAILED`] for
/// every error it reports.
fn answer_of(output: &Output) -> Answer {
    if output.status.success() {
        return printed_manifest(&String::from_utf8_lossy(&output.stdout));
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if says_there_is_no_manifest(output.status, &stderr) {
        assert!(
            !stderr.is_empty(),
            "Cargo's no-manifest error is a line of stderr, so stderr holds it"
        );
        return Answer::NoManifest(stderr);
    }
    if stderr.is_empty() {
        // Nothing was said, so the status is all there is to report: an exit
        // code, or the signal that ended it.
        return Answer::Failed(format!("{}, with nothing on stderr", output.status));
    }
    Answer::Failed(stderr)
}

/// The answer a `cargo locate-project` that exited successfully stands for,
/// given what it printed on `stdout`.
///
/// Cargo prints the absolute path of a `Cargo.toml`. Anything else, an empty
/// line above all, has not said where the project is, so it is a failure
/// that quotes it: taken for a manifest, it would be one no caller can
/// read, and a directory allowed or refused on no answer at all.
fn printed_manifest(stdout: &str) -> Answer {
    let printed = stdout.trim();
    let path = Path::new(printed);
    if is_a_manifest_path(path) {
        return Answer::Manifest(path.to_path_buf());
    }
    Answer::Failed(format!(
        "it exited successfully but printed `{printed}`, which is not the path of a Cargo.toml"
    ))
}

/// Whether `path` is what Cargo prints for a manifest: an absolute path to a
/// file called `Cargo.toml`, which always has a directory above it.
fn is_a_manifest_path(path: &Path) -> bool {
    path.is_absolute() && path.file_name() == Some(OsStr::new("Cargo.toml"))
}

/// Whether a `cargo locate-project` that ended with `status` and printed
/// `stderr` is Cargo saying there is no manifest at or above the directory.
///
/// Any line of `stderr` may be it, so a warning Cargo prints ahead of its
/// error does not hide the answer.
fn says_there_is_no_manifest(status: ExitStatus, stderr: &str) -> bool {
    match status.code() {
        Some(CARGO_FAILED) => stderr.lines().any(is_the_no_manifest_error),
        Some(_) | None => false,
    }
}

/// Whether `line` is Cargo's error for a directory with no `Cargo.toml` at
/// or above it: [`NO_MANIFEST_OPENING`], the directory, then
/// [`NO_MANIFEST_CLOSING`].
fn is_the_no_manifest_error(line: &str) -> bool {
    line.strip_prefix(NO_MANIFEST_OPENING)
        .is_some_and(|rest| rest.contains(NO_MANIFEST_CLOSING))
}

/// The failure of a `cargo locate-project` that gave none of the answers
/// ritual reads, in what it printed.
fn not_answered(words: &str) -> Failure {
    assert!(
        !words.is_empty(),
        "every unanswered call says how: Cargo's words, or `answer_of`'s exit status"
    );
    Failure::new(format!("cargo locate-project failed: {words}"))
}

/// The root of the workspace Cargo resolves for `directory`: the directory
/// holding the root manifest.
///
/// Found with `cargo locate-project --workspace`, which resolves nothing and
/// so writes nothing, not even a lockfile. That is why a task asks it before
/// its first `cargo metadata`, the call that can rewrite `Cargo.lock`: it can
/// look at the project, and record what a later call may write, without
/// having touched it. [`lockfile`] is built on this, so there is one way to
/// find the root.
///
/// The path is as Cargo reports it, which is resolved through symbolic links
/// when the working directory is.
///
/// # Examples
///
/// ```no_run
/// use rituals::Failure;
/// use rituals_compose::workspace;
///
/// // Needs a real project on disk and runs `cargo`, so this example is
/// // `no_run`.
/// let directory = std::env::current_dir()
///     .map_err(|error| Failure::new("reading the current directory failed").caused_by(error))?;
/// let root = workspace::root(&directory)?;
/// println!("the project is in {}", root.display());
/// # Ok::<(), Failure>(())
/// ```
///
/// # Errors
///
/// Returns a [`Failure`] naming `cargo locate-project` when cargo could not
/// be started, and `cargo locate-project failed: ` with what it printed
/// otherwise: Cargo's own words when it found no workspace for `directory`,
/// the same condition in which `cargo metadata` would fail, and a `cargo`
/// that could not run in its own.
pub fn root(directory: &Path) -> Result<PathBuf, Failure> {
    match locate(directory)? {
        Located::Root(root_manifest) => Ok(directory_of(&root_manifest)),
        Located::NoManifest(words) | Located::Unplaced(words) => Err(not_answered(&words)),
    }
}

/// The directory holding the manifest `cargo locate-project` printed.
///
/// What Cargo printed was checked where it was read: `printed_manifest`
/// makes a [`Located::Root`] only of an absolute path to a `Cargo.toml`, and
/// such a path always has a directory above it.
fn directory_of(root_manifest: &Path) -> PathBuf {
    assert!(
        is_a_manifest_path(root_manifest),
        "`printed_manifest` makes a manifest only of an absolute path to a Cargo.toml"
    );
    let directory = root_manifest.parent().map_or_else(
        || unreachable!("an absolute path to a file has a directory above it"),
        Path::to_path_buf,
    );
    assert!(
        directory.is_absolute(),
        "an absolute path's parent is at least the root directory"
    );
    directory
}

/// The `Cargo.lock` a `cargo metadata` run in `directory` may write.
///
/// `cargo metadata` creates or rewrites the lockfile when it is missing or
/// behind the manifests, and the one it writes is beside the root manifest
/// of the workspace Cargo resolves for `directory`: [`root`]'s directory.
/// Found without resolving anything, so without writing anything. A run that records this path in
/// [`Changes`](crate::rollback::Changes) before running `cargo metadata` can
/// put the lockfile back, byte for byte or to absent, whatever directory of
/// the workspace it ran from;
/// [`metadata::fetch_recording`](crate::metadata::fetch_recording) does
/// both, and is how this crate's own callers fetch.
///
/// # Examples
///
/// ```no_run
/// use rituals::Failure;
/// use rituals_compose::rollback::{self, Wording};
/// use rituals_compose::workspace;
///
/// // Needs a real project on disk and runs `cargo`, so this example is
/// // `no_run`.
/// let directory = std::env::current_dir()
///     .map_err(|error| Failure::new("reading the current directory failed").caused_by(error))?;
/// let lockfile = workspace::lockfile(&directory)?;
/// let root = workspace::root(&directory)?;
/// let wording = Wording::project(&root, "running `cargo ritual import greeter` again");
/// let created = rollback::attempt(wording, |changes| {
///     changes.run_changing(&[lockfile.as_path()], || {
///         // ... a subprocess that may write the lockfile.
///         Ok(())
///     })?;
///     Ok(changes.recorded_as_absent(&lockfile))
/// })?;
/// println!("{}", if created { "created Cargo.lock" } else { "updated Cargo.lock" });
/// # Ok::<(), Failure>(())
/// ```
///
/// # Errors
///
/// Fails exactly as [`root`] does.
pub fn lockfile(directory: &Path) -> Result<PathBuf, Failure> {
    root(directory).map(|root| root.join("Cargo.lock"))
}

/// The words one caller's refusal is built from, so
/// [`ensure_the_directory_stands_alone`]'s two rendered sentences can differ
/// by caller without the decision tree itself changing.
///
/// Both rendered sentences read, in full, for `new`:
///
/// ```text
/// refusing `new demo`: /work/acme/tools is inside the Cargo workspace
/// rooted at /work/acme, and a project does not belong inside another
/// project's workspace; run new outside any Cargo workspace, or, if you
/// meant a new command rather than a new project, add it with the
/// enclosing project's own `create demo`
/// ```
///
/// `attempted_command` fills the first slot — the command as a person
/// typed it, without the bin name (`"new demo"`).
/// `why_not_here` fills the clause following "and" — one sentence fragment
/// naming the rule (`"a project does not belong inside another project's
/// workspace"`). `what_to_do_instead` fills the clause following the semicolon —
/// one or more imperatives, naming this run's own name and never a binary,
/// since the project being stood in may call its own command line
/// anything.
///
/// The three fields are public because this is a passive, invariant-free
/// carrier of one caller's own words: no value of any field can be wrong,
/// so there is nothing a constructor would check. The nearest thing to it,
/// [`crate::generated_file::Entry`], keeps its fields private behind a
/// constructor and a getter instead, because its two strings are different
/// kinds of thing — one of them derived by Cargo — and a caller reads one
/// back; `Refusal`'s three are all words the caller wrote, read only by
/// this module's own two renderers, and never read back. A struct literal
/// also has no transposition hazard where a three-argument constructor of
/// three same-typed strings would.
///
/// The caller interpolates its own run's name into `attempted_command` and
/// `what_to_do_instead` before building one — see the example on
/// [`ensure_the_directory_stands_alone`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The command as a person typed it, without the bin name.
    pub attempted_command: String,
    /// One clause, following "and" in both rendered sentences.
    pub why_not_here: String,
    /// One or more imperatives, naming this run's own name and never a
    /// binary.
    pub what_to_do_instead: String,
}

/// Refuses to run where Cargo cannot build a standalone crate.
///
/// That is anywhere inside a declared workspace — the workspace Cargo
/// resolves for `directory` has a `[workspace]` table, so a crate written
/// there is either claimed by it as a member or refused by `cargo build`
/// for not being listed, and does not build on its own either way — or
/// anywhere Cargo finds a manifest but cannot resolve a workspace for it at
/// all.
///
/// An ordinary package with no `[workspace]` table is neither case: Cargo
/// reports it as its own implicit one-package workspace root, and a crate
/// written under it builds standalone. That is also why this check asks
/// `cargo locate-project` rather than walking the tree upward looking for a
/// `[workspace]` table — a walk stopping at the first ancestor
/// manifest that declares one gets the `exclude` case wrong: once a
/// directory the root's `exclude` covers has its own `Cargo.toml`, Cargo
/// reports it as its own implicit root, even though an ancestor above it
/// declares a workspace. Until it has one, Cargo walks past it to the
/// workspace root, and the directory is refused like any other inside it.
///
/// # Examples
///
/// ```
/// use rituals::{Name, Outcome};
/// use rituals_compose::workspace::{self, Refusal};
///
/// fn run(directory: &std::path::Path, name: &Name) -> Outcome {
///     workspace::ensure_the_directory_stands_alone(
///         directory,
///         &Refusal {
///             attempted_command: format!("new {name}"),
///             why_not_here: "a project does not belong inside another project's \
///                            workspace"
///                 .to_string(),
///             what_to_do_instead: format!(
///                 "run new outside any Cargo workspace, or, if you meant a new \
///                  command rather than a new project, add it with the enclosing \
///                  project's own `create {name}`"
///             ),
///         },
///     )?;
///     // ... the rest of a scaffolding task's own work goes here.
///     Ok(())
/// }
///
/// // Never invoked here: a doctest runs inside this repository's own
/// // workspace, so calling it could only ever show the refusal.
/// let _ = run;
/// ```
///
/// # Errors
///
/// Returns `refusal` rendered against a declared workspace root above
/// `directory`, `refusal` rendered against a manifest Cargo cannot resolve
/// a workspace for, or a [`Failure`] naming `cargo locate-project` when
/// cargo itself could not be run, in its own words. A `cargo` that could not
/// run has not said there is no manifest here, so it is never taken for a
/// directory a crate stands alone in.
pub fn ensure_the_directory_stands_alone(directory: &Path, refusal: &Refusal) -> Outcome {
    match locate(directory)? {
        Located::Root(root_manifest) => {
            if manifest::declares_a_workspace(&root_manifest)? {
                return Err(declared_workspace_refusal(
                    directory,
                    refusal,
                    &root_manifest,
                ));
            }
            Ok(())
        }
        Located::Unplaced(cargo_words) => Err(unresolvable_workspace_refusal(
            directory,
            refusal,
            &cargo_words,
        )),
        // No manifest at all, at or above directory: the common case.
        Located::NoManifest(_no_manifest_anywhere) => Ok(()),
    }
}

/// The refusal for a real, declared workspace root above `directory`.
fn declared_workspace_refusal(
    directory: &Path,
    refusal: &Refusal,
    root_manifest: &Path,
) -> Failure {
    let workspace_root = root_manifest
        .parent()
        .map_or_else(|| root_manifest.to_path_buf(), Path::to_path_buf);
    // Standing at the root itself is the common case, and naming one path
    // twice in a row reads as two different places.
    let location = if same_directory(directory, &workspace_root) {
        format!("{} is a Cargo workspace", directory.display())
    } else {
        format!(
            "{} is inside the Cargo workspace rooted at {}",
            directory.display(),
            workspace_root.display()
        )
    };
    Failure::new(format!(
        "refusing `{}`: {location}, and {}; {}",
        refusal.attempted_command, refusal.why_not_here, refusal.what_to_do_instead,
    ))
}

/// Whether `left` and `right` name one directory. Cargo prints the root in
/// its canonical form, which can differ from the caller's spelling by a
/// symlink, so both sides are canonicalized before comparing; a path that
/// cannot be is compared as written.
fn same_directory(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

/// The refusal for a manifest Cargo cannot resolve a workspace for at all —
/// a package sitting under a root that does not list it.
fn unresolvable_workspace_refusal(
    directory: &Path,
    refusal: &Refusal,
    cargo_stderr: &str,
) -> Failure {
    Failure::new(format!(
        "refusing `{}` in {}: cargo cannot resolve a workspace for that directory, and {}; {} \
         — {cargo_stderr}",
        refusal.attempted_command,
        directory.display(),
        refusal.why_not_here,
        refusal.what_to_do_instead,
    ))
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, ExitStatus, Output};

    use super::{
        Answer, Located, Refusal, answer_of, directory_of, ensure_the_directory_stands_alone,
        locate, locate_with, lockfile, root,
    };
    use crate::test_support::{ScratchDir, TestOutcome};

    /// What `cargo locate-project` printed in an empty directory, on 1.85.0,
    /// 1.94.1, 1.95.0 and 1.99.1 alike, exiting 101, with the scratch
    /// directory it named respelled `/work/empty`.
    const CAPTURED_NO_MANIFEST: &str =
        "error: could not find `Cargo.toml` in `/work/empty` or any parent directory";

    /// What 1.95.0 printed in the same directory holding a `cargo.toml`, in
    /// the wrong case, exiting 101.
    const CAPTURED_NO_MANIFEST_BUT_LOWERCASE: &str = "error: could not find `Cargo.toml` in \
         `/work/empty` or any parent directory, but found cargo.toml please try to rename it \
         to Cargo.toml";

    /// What 1.95.0's `cargo locate-project --workspace` printed in a package
    /// under a root that does not list it, exiting 101, with the scratch
    /// directory respelled `/work/acme`.
    const CAPTURED_UNLISTED_MEMBER: &str = "error: current package believes it's in a \
         workspace when it's not:\ncurrent:   /work/acme/member/Cargo.toml\nworkspace: \
         /work/acme/Cargo.toml\n\nthis may be fixable by adding `member` to the \
         `workspace.members` array of the manifest located at: /work/acme/Cargo.toml\n\
         Alternatively, to keep it out of the workspace, add the package to the \
         `workspace.exclude` array, or add an empty `[workspace]` table to the package's \
         manifest.";

    /// What rustup's `cargo` printed when the toolchain it was told to use is
    /// not installed, exiting 1: a `cargo` that never ran.
    const CAPTURED_RUSTUP_NO_TOOLCHAIN: &str = "error: override toolchain 'nope' is not \
         installed: the RUSTUP_TOOLCHAIN environment variable specifies an uninstalled \
         toolchain";

    /// The output of a process that exited with `code`, printing `stdout` and
    /// `stderr`, each with the line break a process ends its last line with.
    fn exited(code: i32, stdout: &str, stderr: &str) -> Output {
        Output {
            // A wait status holds the exit code in its second byte.
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    #[test]
    fn a_printed_path_is_the_manifest_answer() {
        assert_eq!(
            answer_of(&exited(0, "/work/acme/Cargo.toml\n", "")),
            Answer::Manifest(PathBuf::from("/work/acme/Cargo.toml"))
        );
    }

    /// Cargo's error for no manifest, in each form it was seen in, and after
    /// a warning line ahead of it, is the no-manifest answer, keeping every
    /// word Cargo printed.
    #[test]
    fn cargos_no_manifest_error_is_the_no_manifest_answer() {
        let warned = format!("warning: an unrelated warning\n{CAPTURED_NO_MANIFEST}");
        for stderr in [
            CAPTURED_NO_MANIFEST,
            CAPTURED_NO_MANIFEST_BUT_LOWERCASE,
            warned.as_str(),
        ] {
            assert_eq!(
                answer_of(&exited(101, "", &format!("{stderr}\n"))),
                Answer::NoManifest(stderr.to_string())
            );
        }
    }

    /// Only Cargo's own exit status makes those words its answer: the same
    /// line from a process exiting 1 is not Cargo's, and neither is half of
    /// the error.
    #[test]
    fn the_no_manifest_words_are_its_answer_only_in_full_and_with_cargos_status() {
        for (code, stderr) in [
            (1, CAPTURED_NO_MANIFEST),
            (101, "error: could not find `Cargo.toml` in `/work/empty`"),
            (
                101,
                "note: could not find `Cargo.toml` in `/work/empty` or any parent directory",
            ),
        ] {
            assert_eq!(
                answer_of(&exited(code, "", &format!("{stderr}\n"))),
                Answer::Failed(stderr.to_string()),
                "exiting {code}"
            );
        }
    }

    /// A `cargo` that never ran, and Cargo's other errors, are failures in
    /// their own words, never "no manifest".
    #[test]
    fn every_other_failure_is_a_failure_in_its_own_words() {
        for (code, stderr) in [
            (1, CAPTURED_RUSTUP_NO_TOOLCHAIN),
            (101, CAPTURED_UNLISTED_MEMBER),
        ] {
            assert_eq!(
                answer_of(&exited(code, "", &format!("{stderr}\n"))),
                Answer::Failed(stderr.to_string())
            );
        }
    }

    /// A failure that printed nothing is reported by how it ended: its exit
    /// code, or the signal that stopped it.
    #[test]
    fn a_failure_that_printed_nothing_says_how_it_ended() {
        assert_eq!(
            answer_of(&exited(3, "", "")),
            Answer::Failed("exit status: 3, with nothing on stderr".to_string())
        );
        let killed = Output {
            status: ExitStatus::from_raw(9),
            stdout: Vec::new(),
            stderr: Vec::new(),
        };
        let expected = format!("{}, with nothing on stderr", killed.status);
        assert!(
            expected.starts_with("signal: 9"),
            "the status names the signal: {expected}"
        );
        assert_eq!(answer_of(&killed), Answer::Failed(expected));
    }

    /// The real Cargo, asked in an empty directory, answers "no manifest",
    /// in exactly the words it prints when asked directly.
    #[test]
    fn the_real_cargo_finds_no_manifest_in_an_empty_directory() -> TestOutcome {
        let scratch = ScratchDir::new("locate-no-manifest")?;
        let cargo = std::env::var_os("CARGO").ok_or("CARGO is set for every test cargo runs")?;
        let asked_directly = Command::new(cargo)
            .args([
                "locate-project",
                "--workspace",
                "--message-format",
                "plain",
                "--color",
                "never",
            ])
            .current_dir(scratch.path())
            .output()?;
        let printed = String::from_utf8_lossy(&asked_directly.stderr)
            .trim()
            .to_string();
        assert!(
            printed.starts_with("error: could not find `Cargo.toml` in `"),
            "expected Cargo's no-manifest error, as it was seen when this was written: {printed}"
        );

        assert_eq!(
            locate(scratch.path()).map_err(|failure| failure.with_causes().to_string())?,
            Located::NoManifest(printed)
        );
        Ok(())
    }

    /// A Cargo told to colour its output, as `CARGO_TERM_COLOR=always` does
    /// in CI, still answers "no manifest" in an empty directory, in plain
    /// words. Coloured, its error opens with escape codes and would read as
    /// a failure.
    #[test]
    fn a_cargo_told_to_colour_still_finds_no_manifest_in_plain_words() -> TestOutcome {
        let scratch = ScratchDir::new("locate-no-manifest-coloured")?;
        let coloured = || {
            let mut command = crate::cargo::command();
            command.env("CARGO_TERM_COLOR", "always");
            command
        };

        let located = locate_with(&coloured, scratch.path())
            .map_err(|failure| failure.with_causes().to_string())?;
        assert!(
            matches!(&located, Located::NoManifest(words) if !words.contains('\u{1b}')),
            "expected no manifest, in words with no escape codes: {located:?}"
        );
        Ok(())
    }

    /// The real Cargo finds the workspace root from a member.
    #[test]
    fn the_real_cargo_finds_the_root_from_a_member() -> TestOutcome {
        let (scratch, resolved) = a_workspace_with_a_member("locate-root")?;

        assert_eq!(
            locate(&scratch.path().join("member"))
                .map_err(|failure| failure.with_causes().to_string())?,
            Located::Root(resolved.join("Cargo.toml"))
        );
        Ok(())
    }

    /// A package under a root that does not list it is a manifest Cargo
    /// cannot place, with what `--workspace` said about it: the answer
    /// `locate` reaches only through its second question.
    #[test]
    fn the_real_cargo_cannot_place_a_package_under_an_unlisting_root() -> TestOutcome {
        let scratch = ScratchDir::new("locate-unplaced")?;
        let member = scratch.path().join("not-listed");
        std::fs::create_dir_all(member.join("src"))?;
        std::fs::write(
            scratch.path().join("Cargo.toml"),
            "[workspace]\nmembers = []\nresolver = \"3\"\n",
        )?;
        std::fs::write(
            member.join("Cargo.toml"),
            "[package]\nname = \"not-listed\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )?;
        std::fs::write(member.join("src/lib.rs"), "")?;

        let located = locate(&member).map_err(|failure| failure.with_causes().to_string())?;
        assert!(
            matches!(
                &located,
                Located::Unplaced(words)
                    if words.starts_with("error: current package believes it's in a workspace")
            ),
            "expected a manifest Cargo cannot place, in its own words: {located:?}"
        );
        Ok(())
    }

    /// Writes a shell script holding `body` as `cargo` in `directory`, and
    /// returns its path, for [`stub_command`] to run.
    fn a_stub_cargo(directory: &Path, body: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
        let script = directory.join("cargo");
        std::fs::write(&script, body)?;
        Ok(script)
    }

    /// A command that runs the stub `script` the way `cargo` is run, its
    /// arguments after it.
    ///
    /// The script is read by `/bin/sh` rather than executed itself. Tests run
    /// in parallel threads, and a process another thread forks while this
    /// one is writing the script holds the file open for writing until that
    /// process execs, so executing the script straight after writing it can
    /// fail with "text file busy". A file `sh` only reads has no such race.
    fn stub_command(script: &Path) -> Command {
        let mut command = Command::new("/bin/sh");
        command.arg(script);
        command
    }

    /// A `cargo` that cannot run fails both questions, and `locate` fails
    /// with what it said, rather than answering "no manifest".
    #[test]
    fn a_cargo_that_cannot_run_is_a_failure_in_its_own_words() -> TestOutcome {
        let scratch = ScratchDir::new("locate-cannot-run")?;
        let stub = a_stub_cargo(
            scratch.path(),
            "echo 'error: no toolchain is set for this directory' >&2\nexit 1\n",
        )?;

        let failure = locate_with(&|| stub_command(&stub), scratch.path())
            .err()
            .ok_or("a cargo that cannot run must not answer")?;
        assert_eq!(
            failure.to_string(),
            "cargo locate-project failed: error: no toolchain is set for this directory"
        );
        Ok(())
    }

    /// A `cargo` that exits successfully and prints nothing has not said
    /// where the directory is, so `locate` fails rather than answering a
    /// manifest no caller could read.
    #[test]
    fn a_cargo_that_succeeds_saying_nothing_is_a_failure() -> TestOutcome {
        let scratch = ScratchDir::new("locate-silent-success")?;
        let stub = a_stub_cargo(scratch.path(), "exit 0\n")?;

        let failure = locate_with(&|| stub_command(&stub), scratch.path())
            .err()
            .ok_or("a cargo that printed no manifest must not answer")?;
        assert_eq!(
            failure.to_string(),
            "cargo locate-project failed: it exited successfully but printed ``, which is not \
             the path of a Cargo.toml"
        );
        Ok(())
    }

    /// A `cargo` that fails `--workspace` in words of its own and then says
    /// there is no manifest has not said where the directory is: the first
    /// failure stands.
    #[test]
    fn a_failure_then_no_manifest_is_the_first_failure() -> TestOutcome {
        let scratch = ScratchDir::new("locate-failure-then-none")?;
        let stub = a_stub_cargo(
            scratch.path(),
            &format!(
                "if [ \"$2\" = --workspace ]; then echo 'error: the registry is locked' >&2; \
                 exit 101; fi\necho '{CAPTURED_NO_MANIFEST}' >&2\nexit 101\n"
            ),
        )?;

        let failure = locate_with(&|| stub_command(&stub), scratch.path())
            .err()
            .ok_or("an inconsistent cargo must not answer")?;
        assert_eq!(
            failure.to_string(),
            "cargo locate-project failed: error: the registry is locked"
        );
        Ok(())
    }

    #[test]
    fn a_cargo_that_cannot_be_started_is_a_failure_naming_the_call() -> TestOutcome {
        let scratch = ScratchDir::new("locate-cannot-start")?;
        let missing = scratch.path().join("no-such-cargo");

        let failure = locate_with(&|| Command::new(&missing), scratch.path())
            .err()
            .ok_or("a cargo that cannot be started must not answer")?;
        assert_eq!(failure.to_string(), "running `cargo locate-project` failed");
        Ok(())
    }

    /// A fixed [`Refusal`] every test below shares — the wording is not
    /// under test here, only the decision tree and that all three fields
    /// reach the rendered message.
    fn a_refusal() -> Refusal {
        Refusal {
            attempted_command: "new demo".to_string(),
            why_not_here: "a project does not belong inside another project's workspace"
                .to_string(),
            what_to_do_instead: "run new outside any Cargo workspace".to_string(),
        }
    }

    #[test]
    fn running_outside_any_workspace_is_allowed() -> Result<(), Box<dyn std::error::Error>> {
        let scratch = ScratchDir::new("outside")?;
        let result = ensure_the_directory_stands_alone(scratch.path(), &a_refusal());
        assert!(
            result.is_ok(),
            "expected a bare temp dir with no manifest anywhere above it to be allowed: \
             {result:?}"
        );
        Ok(())
    }

    #[test]
    fn a_plain_package_with_no_workspace_table_is_allowed() -> Result<(), Box<dyn std::error::Error>>
    {
        let scratch = ScratchDir::new("plain-package")?;
        std::fs::create_dir_all(scratch.path().join("src"))?;
        std::fs::write(
            scratch.path().join("Cargo.toml"),
            "[package]\nname = \"pkg\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )?;
        std::fs::write(scratch.path().join("src/lib.rs"), "")?;

        let result = ensure_the_directory_stands_alone(scratch.path(), &a_refusal());
        assert!(
            result.is_ok(),
            "expected an ordinary package with no [workspace] table to be allowed: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn a_declared_virtual_workspace_root_is_refused() -> Result<(), Box<dyn std::error::Error>> {
        let scratch = ScratchDir::new("virtual-workspace")?;
        std::fs::write(
            scratch.path().join("Cargo.toml"),
            "[workspace]\nmembers = []\nresolver = \"3\"\n",
        )?;

        let result = ensure_the_directory_stands_alone(scratch.path(), &a_refusal());
        assert!(
            result.is_err(),
            "expected a declared workspace root to be refused"
        );
        if let Err(error) = result {
            let message = error.to_string();
            assert!(message.contains(&scratch.path().display().to_string()));
            assert!(
                message.contains("is a Cargo workspace"),
                "message was: {message}"
            );
            assert!(
                !message.contains("rooted at"),
                "standing at the root names it once: {message}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_directory_below_a_declared_root_names_both() -> Result<(), Box<dyn std::error::Error>> {
        let scratch = ScratchDir::new("below-root")?;
        std::fs::write(
            scratch.path().join("Cargo.toml"),
            "[workspace]\nmembers = []\nresolver = \"3\"\n",
        )?;
        let below = scratch.path().join("tools");
        std::fs::create_dir_all(&below)?;

        let result = ensure_the_directory_stands_alone(&below, &a_refusal());
        assert!(
            result.is_err(),
            "expected a directory below a root to be refused"
        );
        if let Err(error) = result {
            let message = error.to_string();
            assert!(
                message.contains(&below.display().to_string()),
                "message was: {message}"
            );
            assert!(
                message.contains("is inside the Cargo workspace rooted at"),
                "message was: {message}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_directory_the_roots_exclude_covers_is_allowed() -> Result<(), Box<dyn std::error::Error>> {
        let scratch = ScratchDir::new("excluded")?;
        let excluded = scratch.path().join("excluded-member");
        std::fs::create_dir_all(excluded.join("src"))?;
        std::fs::write(
            scratch.path().join("Cargo.toml"),
            "[workspace]\nmembers = []\nexclude = [\"excluded-member\"]\nresolver = \"3\"\n",
        )?;
        std::fs::write(
            excluded.join("Cargo.toml"),
            "[package]\nname = \"excluded-member\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )?;
        std::fs::write(excluded.join("src/lib.rs"), "")?;

        // This is the case a tree walk (stopping at the first ancestor
        // manifest with a [workspace] table) would get wrong: with a
        // manifest of its own, Cargo reports the excluded directory as its
        // own root, not the workspace it sits under, since the workspace's
        // own manifest excludes it.
        let result = ensure_the_directory_stands_alone(&excluded, &a_refusal());
        assert!(
            result.is_ok(),
            "expected a directory the root's exclude covers to be allowed: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn a_package_under_an_unlisting_root_is_refused_with_cargos_own_text()
    -> Result<(), Box<dyn std::error::Error>> {
        let scratch = ScratchDir::new("unlisting-root")?;
        let member = scratch.path().join("not-listed");
        std::fs::create_dir_all(member.join("src"))?;
        std::fs::write(
            scratch.path().join("Cargo.toml"),
            "[workspace]\nmembers = []\nresolver = \"3\"\n",
        )?;
        std::fs::write(
            member.join("Cargo.toml"),
            "[package]\nname = \"not-listed\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )?;
        std::fs::write(member.join("src/lib.rs"), "")?;

        let result = ensure_the_directory_stands_alone(&member, &a_refusal());
        assert!(
            result.is_err(),
            "expected a package under a root that does not list it to be refused"
        );
        if let Err(error) = result {
            let message = error.to_string();
            assert!(message.contains("cargo cannot resolve a workspace for that directory"));
            // Cargo's own text is passed through, not paraphrased: asked the
            // same question directly, cargo's answer appears whole in the
            // refusal.
            let cargo =
                std::env::var_os("CARGO").ok_or("CARGO is set for every test cargo runs")?;
            let cargo_answer = std::process::Command::new(cargo)
                .args([
                    "locate-project",
                    "--workspace",
                    "--message-format",
                    "plain",
                    "--color",
                    "never",
                ])
                .current_dir(&member)
                .output()?;
            let cargo_stderr = String::from_utf8_lossy(&cargo_answer.stderr);
            let cargo_stderr = cargo_stderr.trim();
            assert!(
                !cargo_answer.status.success() && !cargo_stderr.is_empty(),
                "expected cargo itself to refuse this directory, with a reason"
            );
            assert!(
                message.contains(cargo_stderr),
                "expected cargo's own text in the refusal:\ncargo: {cargo_stderr}\nrefusal: {message}"
            );
        }
        Ok(())
    }

    /// The renderer is checked here too, not only the decision tree that
    /// calls it: a declared-workspace refusal must carry all three of the
    /// caller's own clauses, verbatim, and the workspace root
    /// `cargo locate-project` located — not a paraphrase of any of them.
    #[test]
    fn the_declared_workspace_sentence_carries_every_clause_and_the_located_root()
    -> Result<(), Box<dyn std::error::Error>> {
        let scratch = ScratchDir::new("sentence-carries-clauses")?;
        std::fs::write(
            scratch.path().join("Cargo.toml"),
            "[workspace]\nmembers = []\nresolver = \"3\"\n",
        )?;
        let refusal = Refusal {
            attempted_command: "new inner".to_string(),
            why_not_here: "a project does not belong inside another project's workspace"
                .to_string(),
            what_to_do_instead: "run new outside any Cargo workspace".to_string(),
        };

        let result = ensure_the_directory_stands_alone(scratch.path(), &refusal);
        assert!(result.is_err(), "expected a declared workspace to refuse");
        if let Err(error) = result {
            let message = error.to_string();
            assert!(message.contains("refusing `new inner`"));
            assert!(message.contains(&scratch.path().display().to_string()));
            assert!(message.contains("is a Cargo workspace"));
            assert!(message.contains(&refusal.why_not_here));
            assert!(message.contains(&refusal.what_to_do_instead));
        }
        Ok(())
    }

    /// A workspace at the root of a scratch directory with one member,
    /// `member`, and the scratch directory's own path resolved through
    /// symbolic links, the way Cargo reports the directory it finds.
    fn a_workspace_with_a_member(
        tag: &str,
    ) -> Result<(ScratchDir, std::path::PathBuf), Box<dyn std::error::Error>> {
        let scratch = ScratchDir::new(tag)?;
        std::fs::create_dir_all(scratch.path().join("member/src"))?;
        std::fs::write(
            scratch.path().join("Cargo.toml"),
            "[workspace]\nmembers = [\"member\"]\n",
        )?;
        std::fs::write(
            scratch.path().join("member/Cargo.toml"),
            "[package]\nname = \"member\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )?;
        std::fs::write(scratch.path().join("member/src/lib.rs"), "")?;
        let resolved = std::fs::canonicalize(scratch.path())?;
        Ok((scratch, resolved))
    }

    /// The root is the directory of the root manifest, found from the root
    /// itself, from a member, and from a directory deep inside one.
    #[test]
    fn the_root_is_the_workspaces_directory_from_wherever_it_is_asked() -> TestOutcome {
        let (scratch, resolved) = a_workspace_with_a_member("root-from-anywhere")?;

        for directory in [
            scratch.path().to_path_buf(),
            scratch.path().join("member"),
            scratch.path().join("member/src"),
        ] {
            assert_eq!(
                root(&directory).map_err(|failure| failure.with_causes().to_string())?,
                resolved,
                "asked from {}",
                directory.display()
            );
        }
        Ok(())
    }

    #[test]
    fn asking_for_the_root_writes_nothing() -> TestOutcome {
        let (scratch, _resolved) = a_workspace_with_a_member("root-writes-nothing")?;

        root(&scratch.path().join("member"))
            .map_err(|failure| failure.with_causes().to_string())?;

        assert!(
            !scratch.path().join("Cargo.lock").exists(),
            "locating the root must not resolve anything, so it must not write a lockfile"
        );
        Ok(())
    }

    #[test]
    fn a_directory_in_no_project_has_no_root_and_cargo_says_why() -> TestOutcome {
        let scratch = ScratchDir::new("root-no-project")?;

        let failure = root(scratch.path()).err().ok_or("expected a failure")?;

        assert!(
            failure
                .to_string()
                .starts_with("cargo locate-project failed: "),
            "expected cargo's own words after the command: {failure}"
        );
        Ok(())
    }

    /// The lockfile `cargo metadata` would write is beside the root manifest,
    /// whichever directory it is run from, and is found the way the root is.
    #[test]
    fn the_lockfile_is_beside_the_root_manifest() -> TestOutcome {
        let (scratch, resolved) = a_workspace_with_a_member("lockfile-beside-root")?;

        assert_eq!(
            lockfile(&scratch.path().join("member/src"))
                .map_err(|failure| failure.with_causes().to_string())?,
            resolved.join("Cargo.lock")
        );
        Ok(())
    }

    #[test]
    fn a_directory_in_no_project_has_no_lockfile_and_cargo_says_why() -> TestOutcome {
        let scratch = ScratchDir::new("lockfile-no-project")?;

        let failure = lockfile(scratch.path()).err().ok_or("expected a failure")?;

        assert_eq!(
            Some(failure.to_string()),
            root(scratch.path())
                .err()
                .map(|failure| failure.to_string()),
            "the lockfile fails exactly as the root does"
        );
        Ok(())
    }

    #[test]
    fn a_success_that_printed_no_manifest_path_is_a_failure_that_quotes_it() {
        for printed in [
            "",
            "/",
            "Cargo.toml",
            "/work/acme/",
            "/work/acme/Cargo.lock",
        ] {
            assert_eq!(
                answer_of(&exited(0, &format!("{printed}\n"), "")),
                Answer::Failed(format!(
                    "it exited successfully but printed `{printed}`, which is not the path of \
                     a Cargo.toml"
                ))
            );
        }
    }

    #[test]
    fn the_directory_of_a_printed_manifest_is_the_one_holding_it() {
        assert_eq!(
            directory_of(std::path::Path::new("/work/acme/Cargo.toml")),
            std::path::PathBuf::from("/work/acme")
        );
    }
}
