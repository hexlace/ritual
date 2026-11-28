//! Preparing and writing everything `remove` does, putting the project back
//! if it is refused or a write fails, and, once nothing can, deleting a
//! private task's directory or saying why a shared one's is kept.
//
// `redundant_pub_crate` (clippy nursery) wants `pub` here because this
// module is private, but `pub(crate)` is the visibility that is actually
// true — it stays correct if this module is ever re-exported at a different
// level — so the nursery lint gives way.
#![expect(
    clippy::redundant_pub_crate,
    reason = "pub(crate) reflects this module's actual visibility even though the enclosing \
              module is private; see the note above"
)]

use std::fmt::Display;
use std::path::{Path, PathBuf};

use rituals::{CommandLine, Failure, Name, Outcome, report};
use rituals_compose::generated_file::{self, Regenerated};
use rituals_compose::manifest::Manifests;
use rituals_compose::metadata::{self, Metadata};
use rituals_compose::rollback::{self, Changes, Wording};

/// What `remove` does with the directory of the crate a key imports, decided
/// by whether the crate is a workspace member and by its `publish` alone,
/// wherever in the workspace it lives.
pub(crate) enum Directory {
    /// The key imports no workspace member: a crate from a registry or git,
    /// one at a path outside the workspace, or nothing at all. Nothing of it
    /// is in this project to delete, and the report says nothing of it.
    NotAMember,
    /// A private member, whose `publish` is `false`: one of this project's
    /// rituals, deleted once every write has succeeded.
    Deleted(Member),
    /// A shared member, whose `publish` is anything else: the product's own
    /// crate, which `remove` stops importing and leaves where it is, its
    /// `members` entry included, and says so.
    Kept(Kept),
}

/// A workspace member whose directory `remove` deletes.
pub(crate) struct Member {
    /// The directory, as `cargo metadata` gives it.
    pub(crate) directory: PathBuf,
    /// The directory from the workspace root, as the report names it.
    pub(crate) relative: String,
    /// The directory from git's top level, which the advice for getting it
    /// back spells with the `:/` pathspec magic so it works from anywhere in
    /// the project.
    pub(crate) from_top_level: PathBuf,
}

/// A shared workspace member whose directory `remove` keeps.
pub(crate) struct Kept {
    /// The directory, as `cargo metadata` gives it.
    pub(crate) directory: PathBuf,
    /// The directory from the workspace root, as the report names it.
    pub(crate) relative: String,
}

/// Whether Cargo still counts a kept directory a workspace member once its
/// import is gone.
///
/// Cargo makes a path dependency inside the workspace root a member on its
/// own, so a crate that was a member only because the composed CLI depended
/// on it stops being one when that dependency goes. `remove` writes no
/// `members` entry the import never wrote, so its report says so instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Membership {
    /// Something else still makes it a member: a `members` entry, a glob, or
    /// another member's path dependency.
    StillAMember,
    /// Nothing does, and Cargo refuses to build it on its own until
    /// `[workspace] members` or `exclude` names it.
    NoLongerAMember,
}

/// Everything `remove` is about to write, captured before the first write.
///
/// [`finish`] prepares it and runs the writes inside one
/// [`rollback::attempt`], so a run that is refused or fails partway is put
/// back: a `remove` that does not finish leaves the project exactly as it
/// found it, and says so.
pub(crate) struct Removal {
    /// The key in `[package.metadata.ritual] tasks`.
    pub(crate) key: String,
    pub(crate) manifests: Manifests,
    pub(crate) workspace_root: PathBuf,
    /// The key the composed CLI's normal dependency for this task is
    /// written under, `None` when it has none. Rust reads `-` and `_` in a
    /// key as one name, so it can be [`Removal::key`]'s other spelling.
    pub(crate) dependency_key: Option<String>,
    /// Whether the `[workspace.dependencies]` entry the dependency inherits
    /// goes too, because nothing else in the workspace depends on it.
    pub(crate) drops_inherited_entry: bool,
    /// What happens to the directory of the crate the key imports.
    pub(crate) directory: Directory,
}

/// What a finished run wrote, for the report.
struct Written {
    regenerated: Regenerated,
    /// Whether the workspace manifest, a different file from the composed
    /// CLI's, was written.
    workspace_manifest: bool,
    /// The project as Cargo reads it once every write is done, which says
    /// whether a kept directory is still a workspace member.
    document: Metadata,
}

/// What a person runs again once they have checked whatever a failed run
/// could not put back: the command that reached this removal, as
/// [`CommandLine::cargo_command`] renders it, then what they typed as the
/// task's name. That command is the key `remove` was mounted under, so the
/// retry can be pasted wherever it was mounted, on its own included.
pub(crate) fn retry(command_line: &CommandLine, argument: &str) -> String {
    format!(
        "running `{} {argument}` again",
        command_line.cargo_command()
    )
}

impl Removal {
    /// The writes, in the order that keeps the project building at every
    /// step: the key leaves `tasks` and the generated file is rewritten
    /// without it before the dependency it mounted is removed, because a
    /// generated file that mounts a dependency that is gone no longer
    /// compiles, and nothing could then regenerate it.
    ///
    /// Ends by asking Cargo to read the edited manifests again, which
    /// refuses a result that no longer resolves and leaves `Cargo.lock`
    /// current for what remains.
    fn write(
        &mut self,
        changes: &mut Changes,
        command_line: &CommandLine,
    ) -> Result<Written, Failure> {
        self.unlist(changes)?;
        let regenerated =
            generated_file::regenerate_recording(changes, command_line, &self.workspace_root)?;
        let workspace_manifest = self.take_out_dependency(changes)?;
        let document =
            self.ensure_it_still_resolves(changes, command_line.identity().package_name())?;
        Ok(Written {
            regenerated,
            workspace_manifest,
            document,
        })
    }

    /// Takes the key out of `tasks` and writes the composed CLI's manifest.
    fn unlist(&mut self, changes: &mut Changes) -> Outcome {
        self.manifests.cli_mut().unlist_task(&self.key)?;
        self.manifests.cli().write(changes)
    }

    /// Removes the key's dependency, the `[workspace.dependencies]` entry
    /// it inherits when nothing else uses it, and the `members` entry of a
    /// member whose directory is deleted, and writes what changed. A kept
    /// directory keeps its `members` entry. Returns whether a workspace
    /// manifest that is a different file from the composed CLI's was written.
    fn take_out_dependency(&mut self, changes: &mut Changes) -> Result<bool, Failure> {
        let Some(dependency_key) = &self.dependency_key else {
            return Ok(false);
        };
        if !self.manifests.cli_mut().remove_dependency(dependency_key) {
            return Err(Failure::new(format!(
                "{} has no dependency called `{dependency_key}` to remove",
                self.manifests.cli().path().display(),
            )));
        }

        let workspace = self.manifests.workspace_mut();
        let mut edited = false;
        if self.drops_inherited_entry {
            edited |= workspace.remove_workspace_dependency(dependency_key);
        }
        match &self.directory {
            Directory::Deleted(member) => {
                edited |= workspace.remove_workspace_member(&member.directory);
            }
            Directory::NotAMember | Directory::Kept(_) => {}
        }

        self.manifests.cli().write(changes)?;
        match (self.manifests.separate_workspace(), edited) {
            (Some(workspace), true) => {
                workspace.write(changes)?;
                Ok(true)
            }
            (Some(_) | None, _) => Ok(false),
        }
    }

    /// Reads the project the way Cargo now does, inside the run so that a
    /// failure puts everything back, checks that the key is gone, and
    /// returns what Cargo read.
    ///
    /// Reading can rewrite `Cargo.lock`, which is recorded first. A
    /// dependency line removed from a manifest leaves the lock stale, and a
    /// build that must not change it fails until something brings it up to
    /// date.
    fn ensure_it_still_resolves(
        &self,
        changes: &mut Changes,
        package: &str,
    ) -> Result<Metadata, Failure> {
        let document = metadata::fetch_recording(changes, &self.workspace_root)?;

        let still_listed = document
            .task_imports(package)?
            .iter()
            .any(|task| task.key() == self.key);
        // A key that is not a valid name could not have been imported by
        // `create` or by a person following the design, and its dependency is
        // not checked here; the generated file already no longer mounts it.
        let still_a_dependency = match Name::new(&self.key) {
            Ok(name) => document
                .locate_project(package)?
                .declares_dependency_key(&name),
            Err(_) => false,
        };
        ensure_it_is_gone(&self.key, still_listed, still_a_dependency)?;
        Ok(document)
    }

    /// Settles the directory once every write has succeeded: deletes a
    /// private member's and reports it, or reports a shared member's as kept,
    /// asking `has_member_in`, which answers from the project as Cargo reads
    /// it now, whether it is still a workspace member.
    ///
    /// A deletion cannot be undone by the rollback; git is the way back. If it
    /// fails partway, the manifests are already updated, and the failure says
    /// so and says how to get back what was deleted.
    fn settle_the_directory(&self, has_member_in: impl FnOnce(&Path) -> bool) -> Outcome {
        match &self.directory {
            Directory::NotAMember => Ok(()),
            Directory::Deleted(member) => {
                std::fs::remove_dir_all(&member.directory).map_err(|error| {
                    deletion_failure(&member.relative, &member.from_top_level, error)
                })?;
                report(format!("deleted {}", member.relative));
                Ok(())
            }
            Directory::Kept(kept) => {
                let membership = if has_member_in(&kept.directory) {
                    Membership::StillAMember
                } else {
                    Membership::NoLongerAMember
                };
                report(kept_line(&kept.relative, membership));
                Ok(())
            }
        }
    }
}

/// Prepares a removal with `prepare` and writes everything it describes:
/// either every write, then the directory settled (deleted, or kept and said
/// so), or none of the writes and a report of why.
///
/// `prepare` runs inside the same [`rollback::attempt`] as the writes, so
/// whatever it records, such as the lockfile its `cargo metadata` may
/// write, is put back when it refuses. `root` is the project's root, which a
/// failure names what it could not put back from, and `argument` is what the
/// person typed as the task's name, for the retry a failure names.
pub(crate) fn finish(
    command_line: &CommandLine,
    root: &Path,
    argument: &str,
    prepare: impl FnOnce(&mut Changes) -> Result<Removal, Failure>,
) -> Outcome {
    let retry = retry(command_line, argument);
    let (removal, written) = rollback::attempt(Wording::project(root, &retry), |changes| {
        let mut removal = prepare(changes)?;
        let written = removal.write(changes, command_line)?;
        Ok((removal, written))
    })?;

    let relative_cli_manifest =
        relative_to(removal.manifests.cli().path(), &removal.workspace_root);
    let relative_workspace_manifest = written.workspace_manifest.then(|| {
        relative_to(
            removal.manifests.workspace().path(),
            &removal.workspace_root,
        )
    });
    for line in report_lines(
        relative_cli_manifest,
        &written.regenerated,
        relative_workspace_manifest,
    ) {
        report(line);
    }

    removal.settle_the_directory(|directory| written.document.has_member_in(directory))
}

/// The lines reported once a run has written everything, one per file and
/// in the order they were written: the composed CLI's manifest, the
/// generated file, then the workspace manifest if it changed.
///
/// The composed CLI's manifest is written twice, and the report is made
/// after the run rather than as it goes so that it names the file once and
/// names nothing a failed run put back.
fn report_lines(
    cli_manifest: &Path,
    regenerated: &impl Display,
    workspace_manifest: Option<&Path>,
) -> Vec<String> {
    let mut lines = vec![
        format!("updated {}", cli_manifest.display()),
        regenerated.to_string(),
    ];
    if let Some(workspace_manifest) = workspace_manifest {
        lines.push(format!("updated {}", workspace_manifest.display()));
    }
    lines
}

/// The line for a shared member's directory that `remove` kept, `relative`
/// spelled from the workspace root: what it kept and why, and, when the
/// import was all that made it a workspace member, that it no longer is and
/// how to build it on its own again.
fn kept_line(relative: &str, membership: Membership) -> String {
    let kept =
        format!("kept {relative}: it is shared (its publish is not false), so it is the product's");
    match membership {
        Membership::StillAMember => format!("{kept}; delete it by hand if nothing ships it"),
        Membership::NoLongerAMember => format!(
            "{kept}; it is no longer a workspace member, so name it in [workspace] members or \
             exclude to build it on its own, or delete it by hand if nothing ships it"
        ),
    }
}

/// Fails if the key is still in `tasks` or is still a dependency after the
/// run's edits, which means an edit did not do what it was meant to.
fn ensure_it_is_gone(key: &str, still_listed: bool, still_a_dependency: bool) -> Outcome {
    match (still_listed, still_a_dependency) {
        (false, false) => Ok(()),
        (true, false) => Err(Failure::new(format!(
            "`{key}` is still in [package.metadata.ritual] tasks after it was removed"
        ))),
        (false, true) => Err(Failure::new(format!(
            "`{key}` is still a dependency after it was removed"
        ))),
        (true, true) => Err(Failure::new(format!(
            "`{key}` is still in [package.metadata.ritual] tasks and still a dependency after \
             it was removed"
        ))),
    }
}

/// The failure for a deletion that did not finish, after the manifests were
/// already updated.
///
/// It says what is done and what is not, in that order, because the rollback
/// has nothing to put back here and must not be taken to have. The advice
/// names the directory from git's top level with the `:/` pathspec magic,
/// since a person may run it from any directory of the project.
fn deletion_failure(directory: &str, from_top_level: &Path, error: std::io::Error) -> Failure {
    Failure::new(format!(
        "deleting {directory} failed partway, and the manifests are already updated; git can \
         give back anything that was deleted (`git checkout -- :/{}`), or delete what is left \
         by hand",
        from_top_level.display()
    ))
    .caused_by(error)
}

/// Renders `path` relative to `workspace_root`, the shape `remove` reports
/// paths in.
fn relative_to<'a>(path: &'a Path, workspace_root: &Path) -> &'a Path {
    path.strip_prefix(workspace_root).unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::path::PathBuf;

    use rituals::{CommandLine, Failure, Identity, Outcome};
    use rituals_compose::manifest::{ManifestPaths, Manifests};
    use rituals_compose::rollback::{self, Changes, Wording};

    use super::{
        Directory, Kept, Member, Membership, Removal, deletion_failure, ensure_it_is_gone,
        kept_line, relative_to, report_lines, retry,
    };
    use crate::test_support::{ScratchDir, Snapshot, TestOutcome, snapshot};

    /// A scratch project: a workspace with the composed CLI and one task
    /// crate `lint`, which the CLI imports by inheriting it from
    /// `[workspace.dependencies]`, ready for the steps of
    /// `Removal::write`, and the undo of a run that fails after them, to be
    /// exercised directly against real files.
    struct ScratchProject {
        _root: ScratchDir,
        workspace_root: PathBuf,
        cli_manifest_path: PathBuf,
        workspace_manifest_path: PathBuf,
    }

    const WORKSPACE_MANIFEST: &str = "[workspace]\nmembers = [\n    \"ritual\",\n    \
        \"tasks/lint\",\n]\nresolver = \"3\"\n\n[workspace.dependencies]\n\
        lint = { path = \"tasks/lint\" }\n";

    const CLI_MANIFEST: &str = "[package]\nname = \"demo-ritual\"\nversion = \"0.1.0\"\n\n\
        [dependencies]\nlint.workspace = true\n\n\
        [package.metadata.ritual]\ntasks = [\n    \"lint\",\n]\n";

    impl ScratchProject {
        fn new(tag: &str) -> Result<Self, Box<dyn Error>> {
            let root = ScratchDir::new(tag)?;
            let workspace_root = root.path().to_path_buf();
            std::fs::create_dir_all(workspace_root.join("ritual/src"))?;
            std::fs::create_dir_all(workspace_root.join("tasks/lint/src"))?;
            std::fs::write(workspace_root.join("tasks/lint/src/lib.rs"), "// lint\n")?;

            let workspace_manifest_path = workspace_root.join("Cargo.toml");
            std::fs::write(&workspace_manifest_path, WORKSPACE_MANIFEST)?;
            let cli_manifest_path = workspace_root.join("ritual/Cargo.toml");
            std::fs::write(&cli_manifest_path, CLI_MANIFEST)?;

            Ok(Self {
                _root: root,
                workspace_root,
                cli_manifest_path,
                workspace_manifest_path,
            })
        }

        /// A project whose composed CLI is the workspace root, so both
        /// manifests are one file.
        fn single_manifest(tag: &str) -> Result<Self, Box<dyn Error>> {
            let project = Self::new(tag)?;
            let combined = format!(
                "[package]\nname = \"demo-ritual\"\nversion = \"0.1.0\"\n\n\
                 [dependencies]\nlint.workspace = true\n\n\
                 [package.metadata.ritual]\ntasks = [\n    \"lint\",\n]\n\n\
                 {WORKSPACE_MANIFEST}"
            );
            std::fs::write(&project.workspace_manifest_path, combined)?;
            Ok(Self {
                cli_manifest_path: project.workspace_manifest_path.clone(),
                ..project
            })
        }

        fn removal(&self) -> Result<Removal, Box<dyn Error>> {
            Ok(Removal {
                key: "lint".to_string(),
                manifests: Manifests::read(&ManifestPaths {
                    cli: self.cli_manifest_path.clone(),
                    workspace: self.workspace_manifest_path.clone(),
                })?,
                workspace_root: self.workspace_root.clone(),
                dependency_key: Some("lint".to_string()),
                drops_inherited_entry: true,
                directory: Directory::Deleted(Member {
                    directory: self.workspace_root.join("tasks/lint"),
                    relative: "tasks/lint".to_string(),
                    from_top_level: PathBuf::from("project/tasks/lint"),
                }),
            })
        }

        /// The same removal, for a `lint` that is shared, and so kept.
        fn keeping(&self) -> Result<Removal, Box<dyn Error>> {
            Ok(Removal {
                directory: Directory::Kept(Kept {
                    directory: self.workspace_root.join("tasks/lint"),
                    relative: "tasks/lint".to_string(),
                }),
                ..self.removal()?
            })
        }

        /// The project's whole tree, symbolic links as links, for the undo
        /// to be checked against.
        fn snapshot(&self) -> Result<Snapshot, Box<dyn Error>> {
            Ok(snapshot(&self.workspace_root)?)
        }
    }

    /// Runs `steps` — the first few of `Removal::write`'s — inside the same
    /// rollback `finish` runs it in, with the same retry wording, then fails
    /// the way the next step would, and returns the failure the rollback
    /// reports. Asserts it is the simulated failure, so a step that failed
    /// is never mistaken for the one simulated after it.
    fn fail_after(
        removal: &mut Removal,
        steps: impl FnOnce(&mut Removal, &mut Changes) -> Outcome,
    ) -> Failure {
        let root = removal.workspace_root.clone();
        let outcome = rollback::attempt(
            Wording::project(&root, &retry(&command_line("ritual", ["remove"]), "lint")),
            |changes| {
                steps(removal, changes)?;
                Err::<(), _>(Failure::new("simulated failure"))
            },
        );
        let Err(reported) = outcome else {
            unreachable!("a run that always ends in Err cannot succeed");
        };
        assert!(
            reported.to_string().starts_with("simulated failure;"),
            "a step before the simulated failure failed: {reported}"
        );
        reported
    }

    /// The membership question for a directory `remove` deletes or never
    /// had, which only a kept directory asks.
    fn not_asked(directory: &std::path::Path) -> bool {
        unreachable!(
            "only a kept directory asks whether it is still a member, not {}",
            directory.display()
        )
    }

    /// A command line built as `bin`, reached through `path`.
    fn command_line(
        bin: &'static str,
        path: impl IntoIterator<Item = &'static str>,
    ) -> CommandLine {
        CommandLine::from_dispatch(
            Identity::from_macro_expansion("demo-ritual", bin, "0.1.0"),
            ["add", "regenerate"],
            path,
        )
    }

    #[test]
    fn the_retry_names_remove_and_what_the_person_typed() {
        assert_eq!(
            retry(&command_line("ritual", ["remove"]), "rituals-core-lint"),
            "running `cargo ritual remove rituals-core-lint` again"
        );
    }

    /// `remove` mounted on its own, under `rm`, in a project made with
    /// `--cli acme`, is reached as `cargo acme rm`; a retry that named
    /// `remove` would send a person to a command that is not there.
    #[test]
    fn the_retry_names_the_key_remove_was_mounted_under() {
        assert_eq!(
            retry(&command_line("acme", ["rm"]), "lint"),
            "running `cargo acme rm lint` again"
        );
    }

    #[test]
    fn undo_after_only_the_key_was_unlisted() -> TestOutcome {
        let project = ScratchProject::new("undo-unlisted")?;
        let before = project.snapshot()?;

        let mut removal = project.removal()?;
        let reported = fail_after(&mut removal, Removal::unlist);

        assert!(
            reported
                .to_string()
                .contains("put the project back as it found it")
        );
        assert_eq!(
            project.snapshot()?,
            before,
            "the tree must be exactly as it started"
        );
        Ok(())
    }

    #[test]
    fn undo_after_the_dependency_and_the_member_entry_were_also_removed() -> TestOutcome {
        let project = ScratchProject::new("undo-dependency-removed")?;
        let before = project.snapshot()?;

        let mut removal = project.removal()?;
        let reported = fail_after(&mut removal, |removal, changes| {
            removal.unlist(changes)?;
            removal.take_out_dependency(changes).map(drop)
        });

        assert!(
            reported
                .to_string()
                .contains("put the project back as it found it")
        );
        assert_eq!(
            project.snapshot()?,
            before,
            "both manifests must be exactly as they started"
        );
        assert!(
            project
                .workspace_root
                .join("tasks/lint/src/lib.rs")
                .is_file(),
            "the directory is deleted only after the run, so the undo has none to restore"
        );
        Ok(())
    }

    /// The steps `remove` takes between the generated file and the final
    /// read: with a separate workspace manifest, the key leaves `tasks`,
    /// the dependency line goes, and so do the inherited
    /// `[workspace.dependencies]` entry and the `members` entry.
    #[test]
    fn the_key_its_dependency_and_its_workspace_entries_are_taken_out() -> TestOutcome {
        let project = ScratchProject::new("take-out")?;
        let mut removal = project.removal()?;

        let root = removal.workspace_root.clone();
        let workspace_written = rollback::attempt(Wording::project(&root, "retry"), |changes| {
            removal.unlist(changes)?;
            removal.take_out_dependency(changes)
        })?;

        assert!(workspace_written, "the workspace manifest changed");
        assert_eq!(
            std::fs::read_to_string(&project.cli_manifest_path)?,
            "[package]\nname = \"demo-ritual\"\nversion = \"0.1.0\"\n\n[dependencies]\n\n\
             [package.metadata.ritual]\ntasks = [\n]\n"
        );
        assert_eq!(
            std::fs::read_to_string(&project.workspace_manifest_path)?,
            "[workspace]\nmembers = [\n    \"ritual\",\n]\nresolver = \"3\"\n\n\
             [workspace.dependencies]\n"
        );
        Ok(())
    }

    /// Another workspace package that depends on the crate keeps the
    /// `[workspace.dependencies]` entry its own dependency inherits.
    #[test]
    fn the_inherited_entry_stays_when_something_else_uses_it() -> TestOutcome {
        let project = ScratchProject::new("inherited-entry-stays")?;
        let mut removal = project.removal()?;
        removal.drops_inherited_entry = false;
        removal.directory = Directory::NotAMember;

        let root = removal.workspace_root.clone();
        rollback::attempt(Wording::project(&root, "retry"), |changes| {
            removal.unlist(changes)?;
            removal.take_out_dependency(changes)
        })?;

        let workspace = std::fs::read_to_string(&project.workspace_manifest_path)?;
        assert!(
            workspace.contains("lint = { path = \"tasks/lint\" }"),
            "the entry is still declared: {workspace}"
        );
        assert!(
            workspace.contains("\"tasks/lint\","),
            "no member was removed either: {workspace}"
        );
        Ok(())
    }

    /// A key that lists no dependency is only taken out of `tasks`: the
    /// manifests have nothing else of it to remove.
    #[test]
    fn a_key_with_no_dependency_leaves_the_manifests_alone() -> TestOutcome {
        let project = ScratchProject::new("no-dependency")?;
        let mut removal = project.removal()?;
        removal.dependency_key = None;
        removal.directory = Directory::NotAMember;
        let workspace_before = std::fs::read_to_string(&project.workspace_manifest_path)?;

        let root = removal.workspace_root.clone();
        let workspace_written = rollback::attempt(Wording::project(&root, "retry"), |changes| {
            removal.unlist(changes)?;
            removal.take_out_dependency(changes)
        })?;

        assert!(!workspace_written);
        assert_eq!(
            std::fs::read_to_string(&project.workspace_manifest_path)?,
            workspace_before
        );
        let cli = std::fs::read_to_string(&project.cli_manifest_path)?;
        assert!(cli.contains("lint.workspace = true"), "{cli}");
        Ok(())
    }

    /// A manifest with no such dependency, though the project said there was
    /// one, fails the run instead of writing as if it had been removed.
    #[test]
    fn a_dependency_that_is_not_in_the_manifest_fails_the_run() -> TestOutcome {
        let project = ScratchProject::new("dependency-missing")?;
        std::fs::write(
            &project.cli_manifest_path,
            CLI_MANIFEST.replace("lint.workspace = true\n", ""),
        )?;
        let before = project.snapshot()?;
        let mut removal = project.removal()?;

        let reported = fail_after_taking_out_a_missing_dependency(&mut removal);

        assert!(
            reported.contains("no dependency called `lint`"),
            "{reported}"
        );
        assert_eq!(project.snapshot()?, before);
        Ok(())
    }

    fn fail_after_taking_out_a_missing_dependency(removal: &mut Removal) -> String {
        let root = removal.workspace_root.clone();
        let outcome = rollback::attempt(
            Wording::project(&root, &retry(&command_line("ritual", ["remove"]), "lint")),
            |changes| {
                removal.unlist(changes)?;
                removal.take_out_dependency(changes)
            },
        );
        match outcome {
            Err(failure) => failure.to_string(),
            Ok(_) => unreachable!("the manifest has no such dependency"),
        }
    }

    /// With the composed CLI as the workspace root there is one manifest,
    /// and every edit must land in it. Two documents read from the one file
    /// would leave only the last one written.
    #[test]
    fn a_composed_cli_that_is_the_workspace_root_has_all_its_edits_in_one_file() -> TestOutcome {
        let project = ScratchProject::single_manifest("single-manifest")?;
        let mut removal = project.removal()?;

        let root = removal.workspace_root.clone();
        let workspace_written = rollback::attempt(Wording::project(&root, "retry"), |changes| {
            removal.unlist(changes)?;
            removal.take_out_dependency(changes)
        })?;

        assert!(
            !workspace_written,
            "there is no second manifest to have written"
        );
        assert_eq!(
            std::fs::read_to_string(&project.cli_manifest_path)?,
            "[package]\nname = \"demo-ritual\"\nversion = \"0.1.0\"\n\n[dependencies]\n\n\
             [package.metadata.ritual]\ntasks = [\n]\n\n\
             [workspace]\nmembers = [\n    \"ritual\",\n]\nresolver = \"3\"\n\n\
             [workspace.dependencies]\n"
        );
        Ok(())
    }

    #[test]
    fn the_report_names_each_file_once() {
        let lines = report_lines(
            std::path::Path::new("ritual/Cargo.toml"),
            &"updated ritual/src/main.rs (tasks: ritual)",
            Some(std::path::Path::new("Cargo.toml")),
        );
        assert_eq!(
            lines,
            [
                "updated ritual/Cargo.toml",
                "updated ritual/src/main.rs (tasks: ritual)",
                "updated Cargo.toml",
            ]
        );

        let without_workspace = report_lines(
            std::path::Path::new("Cargo.toml"),
            &"Cargo.toml is already up to date",
            None,
        );
        assert_eq!(
            without_workspace,
            ["updated Cargo.toml", "Cargo.toml is already up to date"]
        );
    }

    #[test]
    fn a_path_outside_the_workspace_is_reported_as_it_is() {
        assert_eq!(
            relative_to(
                std::path::Path::new("/elsewhere/Cargo.toml"),
                std::path::Path::new("/project")
            ),
            std::path::Path::new("/elsewhere/Cargo.toml")
        );
        assert_eq!(
            relative_to(
                std::path::Path::new("/project/ritual/Cargo.toml"),
                std::path::Path::new("/project")
            ),
            std::path::Path::new("ritual/Cargo.toml")
        );
    }

    /// The directory is deleted last, with everything in it.
    #[test]
    fn the_directory_is_deleted_with_everything_in_it() -> TestOutcome {
        let project = ScratchProject::new("delete")?;
        let removal = project.removal()?;

        removal.settle_the_directory(not_asked)?;

        assert!(!project.workspace_root.join("tasks/lint").exists());
        assert!(
            project.workspace_root.join("ritual/Cargo.toml").is_file(),
            "nothing else is deleted"
        );
        Ok(())
    }

    #[test]
    fn a_key_with_no_member_deletes_nothing() -> TestOutcome {
        let project = ScratchProject::new("delete-nothing")?;
        let mut removal = project.removal()?;
        removal.directory = Directory::NotAMember;
        let before = project.snapshot()?;

        removal.settle_the_directory(not_asked)?;

        assert_eq!(project.snapshot()?, before);
        Ok(())
    }

    /// A shared member's directory is kept whole, and whether it is still a
    /// workspace member is asked about that directory and no other.
    #[test]
    fn a_kept_directory_is_left_as_it_is_and_its_membership_asked_about() -> TestOutcome {
        let project = ScratchProject::new("keep")?;
        let removal = project.keeping()?;
        let before = project.snapshot()?;
        let mut asked = Vec::new();

        removal.settle_the_directory(|directory| {
            asked.push(directory.to_path_buf());
            false
        })?;

        assert_eq!(project.snapshot()?, before, "keeping deletes nothing");
        assert_eq!(asked, [project.workspace_root.join("tasks/lint")]);
        Ok(())
    }

    /// Keeping a shared member takes out exactly what importing it wrote:
    /// the key, the dependency and the `[workspace.dependencies]` entry it
    /// inherits. Its `members` entry is the workspace's, and stays.
    #[test]
    fn a_kept_member_loses_its_import_and_keeps_its_members_entry() -> TestOutcome {
        let project = ScratchProject::new("keep-take-out")?;
        let mut removal = project.keeping()?;

        let root = removal.workspace_root.clone();
        let workspace_written = rollback::attempt(Wording::project(&root, "retry"), |changes| {
            removal.unlist(changes)?;
            removal.take_out_dependency(changes)
        })?;

        assert!(
            workspace_written,
            "the inherited entry left the workspace manifest"
        );
        assert_eq!(
            std::fs::read_to_string(&project.cli_manifest_path)?,
            "[package]\nname = \"demo-ritual\"\nversion = \"0.1.0\"\n\n[dependencies]\n\n\
             [package.metadata.ritual]\ntasks = [\n]\n"
        );
        assert_eq!(
            std::fs::read_to_string(&project.workspace_manifest_path)?,
            "[workspace]\nmembers = [\n    \"ritual\",\n    \"tasks/lint\",\n]\n\
             resolver = \"3\"\n\n[workspace.dependencies]\n"
        );
        Ok(())
    }

    #[test]
    fn the_kept_line_says_why_and_what_to_do_with_it() {
        assert_eq!(
            kept_line("lints/greet", Membership::StillAMember),
            "kept lints/greet: it is shared (its publish is not false), so it is the product's; \
             delete it by hand if nothing ships it"
        );
    }

    /// A crate that was a member only because the composed CLI depended on
    /// it is no longer one once that dependency goes, and Cargo then refuses
    /// to build it on its own; the line says so, and what fixes it.
    #[test]
    fn the_kept_line_says_when_the_directory_is_no_longer_a_member() {
        assert_eq!(
            kept_line("lints/greet", Membership::NoLongerAMember),
            "kept lints/greet: it is shared (its publish is not false), so it is the product's; \
             it is no longer a workspace member, so name it in [workspace] members or exclude \
             to build it on its own, or delete it by hand if nothing ships it"
        );
    }

    /// A directory that cannot be deleted must not be reported as put back:
    /// the manifests are already written by then, and the message has to say
    /// so and say how to get back what was deleted. A directory that is not
    /// there makes `remove_dir_all` fail without needing permissions.
    #[test]
    fn a_deletion_that_fails_says_the_manifests_are_updated_and_how_to_get_the_files_back()
    -> TestOutcome {
        let project = ScratchProject::new("delete-fails")?;
        std::fs::remove_dir_all(project.workspace_root.join("tasks/lint"))?;
        let removal = project.removal()?;

        let Err(failure) = removal.settle_the_directory(not_asked) else {
            return Err("deleting a missing directory should fail".into());
        };

        let message = failure.with_causes().to_string();
        assert!(message.contains("deleting tasks/lint failed"), "{message}");
        assert!(
            message.contains("the manifests are already updated"),
            "{message}"
        );
        assert!(
            message.contains("git checkout -- :/project/tasks/lint"),
            "{message}"
        );
        assert!(
            !message.contains("put the project back"),
            "a failed deletion must not claim the rollback ran: {message}"
        );
        Ok(())
    }

    #[test]
    fn the_deletion_failure_keeps_the_error_that_caused_it() {
        let failure = deletion_failure(
            "tasks/lint",
            std::path::Path::new("tasks/lint"),
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"),
        );
        assert!(
            std::error::Error::source(&failure).is_some_and(|cause| cause.to_string() == "denied"),
            "the failure should carry its cause: {failure:?}"
        );
    }

    #[test]
    fn a_key_that_is_gone_is_accepted() {
        assert!(ensure_it_is_gone("lint", false, false).is_ok());
    }

    #[test]
    fn a_key_still_listed_or_still_a_dependency_is_a_failure_that_says_which() {
        let cases = [
            (
                true,
                false,
                "`lint` is still in [package.metadata.ritual] tasks after",
            ),
            (false, true, "`lint` is still a dependency after"),
            (
                true,
                true,
                "still in [package.metadata.ritual] tasks and still a dependency",
            ),
        ];
        for (listed, dependency, expected) in cases {
            let result = ensure_it_is_gone("lint", listed, dependency);
            assert!(
                matches!(&result, Err(failure) if failure.to_string().contains(expected)),
                "listed={listed} dependency={dependency}: {result:?}"
            );
        }
    }
}
