//! `import <crate> --path <directory>` leaves the dependency's path as
//! Cargo wrote it, the shortest relative path from the CLI crate to the
//! task, unless that path climbs all the way to the filesystem root. Then
//! the project and the task share nothing below `/`, the relative path is a
//! run of `..`s up to the root and the whole path back down, and ritual
//! writes the task's absolute path in its place, whatever form was typed.
//!
//! A project under the system temporary directory and a task beside the
//! `ritual` binary this suite was built with, in this checkout's target
//! directory, share only the root on Linux and macOS as this suite is run,
//! by hand and in CI, so the first story puts the two there. On a machine
//! laid out otherwise it skips out loud, and with `CI` set it fails instead.

mod support;

use std::path::{Component, Path};

use support::checkout::report_skip;
use support::process::{parent_of, ritual_binary};
use support::task_sources::{task_output, write_path_task};
use support::{Project, TempDir, TestOutcome, in_checkout, manifest, path_to_str};

const CRATE: &str = "greeter";
const VERSION: &str = "0.1.0";

/// The first directory below the root on the way to `path`, an absolute
/// path, which is the one thing two paths sharing only the root differ in
/// first.
fn first_directory(path: &Path) -> Option<Component<'_>> {
    path.components().nth(1)
}

/// The `path` the CLI crate's manifest declares for the dependency `key`.
fn written_path(project: &Project, key: &str) -> support::Outcome<String> {
    let cli_manifest = project.cli_manifest()?;
    manifest::dependency_path(&cli_manifest, &["dependencies"], key)
        .map(str::to_string)
        .ok_or_else(|| {
            format!("expected a path dependency `{key}`; manifest was:\n{cli_manifest}").into()
        })
}

#[test]
fn a_task_that_shares_only_the_root_with_the_project_is_written_absolute_and_runs() -> TestOutcome {
    in_checkout(|checkout| {
        let working_dir = TempDir::new("import-path-shares-only-the-root")?;
        // The task sits under the checkout's target directory, inside this
        // workspace's root, which changes nothing: Cargo doesn't check which
        // workspace a path dependency is a member of, and the task's manifest
        // inherits nothing from one.
        let far = TempDir::new_in(parent_of(ritual_binary())?, "import-path-far")?;
        if first_directory(working_dir.path()) == first_directory(far.path()) {
            let reason = format!(
                "it needs a project and a task that share only the root, and {} and {} share {:?}",
                working_dir.path().display(),
                far.path().display(),
                first_directory(far.path())
            );
            // The first story in this suite to fail rather than skip under
            // CI: none before it reads `CI`. It is the only test that runs a
            // whole `import` to an absolute path, and CI's runner keeps the
            // checkout under `/home` and temp under `/tmp`, so a skip there
            // means the layout moved and the proof is gone, which must be red.
            if std::env::var_os("CI").is_some() {
                return Err(format!("CI is set, so this may not skip: {reason}").into());
            }
            report_skip(&reason);
            return Ok(());
        }
        let project = Project::scaffold(checkout, working_dir.path(), "demo", &[])?;
        let task_dir = far.path().join(CRATE);
        write_path_task(&task_dir, checkout, CRATE, VERSION)?;

        project
            .run_cli(&["import", CRATE, "--path", path_to_str(&task_dir)?])?
            .expect_success("`import greeter --path <a directory sharing only the root>`");

        assert_eq!(
            written_path(&project, CRATE)?,
            path_to_str(&task_dir)?,
            "expected the task's absolute path in place of a climb to the root"
        );
        let ran = project.run_cli(&[CRATE])?;
        ran.expect_success("the imported `greeter` command, built from the absolute path");
        assert!(
            ran.stdout.contains(&task_output(CRATE, VERSION)),
            "expected the imported crate to answer; stdout was:\n{}",
            ran.stdout
        );
        Ok(())
    })
}

/// Typed absolute, a task beside the project shares the directory the
/// project is in, so Cargo's relative spelling, which climbs only to that
/// directory, is the one the manifest keeps.
#[test]
fn a_sibling_typed_as_an_absolute_path_keeps_cargos_relative_path() -> TestOutcome {
    in_checkout(|checkout| {
        let working_dir = TempDir::new("import-path-absolute-sibling")?;
        let project = Project::scaffold(checkout, working_dir.path(), "demo", &[])?;
        let task_dir = working_dir.path().join(CRATE);
        write_path_task(&task_dir, checkout, CRATE, VERSION)?;

        project
            .run_cli(&["import", CRATE, "--path", path_to_str(&task_dir)?])?
            .expect_success("`import greeter --path <the absolute path of a sibling>`");

        let climb_to_the_working_dir = project
            .composed_cli_dir()
            .strip_prefix(working_dir.path())?
            .components()
            .map(|_| "../")
            .collect::<String>();
        assert_eq!(
            written_path(&project, CRATE)?,
            format!("{climb_to_the_working_dir}{CRATE}"),
            "expected Cargo's relative path, up to the directory the two share"
        );
        Ok(())
    })
}
