//! A `cargo` that cannot run is reported as that, in its own words, and the
//! run stops before anything is written. It is never read as "there is no
//! project here".
//!
//! `create`, `new` and `remove`, like every command but `regenerate`, first
//! ask `cargo locate-project` where they are.
//! Cargo answers "no project here" with one error of its own, and a `cargo`
//! that cannot run at all fails too, in words of its own. The stories below
//! put [`CargoThatCannotRun`] first on `PATH`, with `CARGO` unset, as it is
//! for a person running an installed binary from a shell, and see that the
//! global `ritual`'s `create` and `new`, and a project's own `create` and
//! `remove`, each refuse with the one line that names the failure, whether
//! or not a project is there. The last story asks the real Cargo with no
//! project above, to see that the answer this has to keep, "no project
//! here", still leads where it did.

mod support;

use std::path::Path;

use support::created::files_in;
use support::process::ritual_binary;
use support::{
    CargoThatCannotRun, Project, RunOutput, TempDir, TestOutcome, assert_trees_identical,
    in_checkout, lockfile, run_binary, run_ritual, snapshot_tree,
};

/// The one line every refusal below is, after the binary's name: the
/// failure of the first Cargo call each command makes, in the stub's words.
fn the_cargo_failure() -> String {
    format!(
        "cargo locate-project failed: error: {}",
        CargoThatCannotRun::SAYS
    )
}

/// Asserts that `result`, the output of `typed` run by the binary named
/// `bin_name`, is a refusal whose whole message is [`the_cargo_failure`].
#[track_caller]
fn assert_refused_naming_the_cargo_failure(result: &RunOutput, bin_name: &str, typed: &str) {
    result.expect_failure(&format!("`{typed}` with a cargo that cannot run"));
    assert_eq!(
        result.sole_line_prefixed_with(bin_name),
        the_cargo_failure(),
        "`{typed}` must name the cargo failure, and nothing else"
    );
    assert_eq!(
        result.stdout, "",
        "`{typed}` refused before it began, so it reports nothing on stdout"
    );
}

/// Runs `arguments` through `binary` in `project`'s root with `stub` as
/// cargo, asserts the refusal names the cargo failure, and that the
/// project's tree and lockfile are byte for byte as they were.
fn assert_refused_and_the_project_left_alone(
    stub: &CargoThatCannotRun,
    binary: &Path,
    project: &Project,
    arguments: &[&str],
) -> TestOutcome {
    let typed = arguments.join(" ");
    let tree_before = snapshot_tree(project.root())?;
    let lockfile_before = lockfile(project.root())?;

    let result = stub.run(binary, project.root(), arguments)?;

    let bin_name = binary
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("the binary has a UTF-8 file name")?;
    assert_refused_naming_the_cargo_failure(&result, bin_name, &typed);
    assert_trees_identical(
        &format!("`{typed}` with a cargo that cannot run must write nothing"),
        &tree_before,
        &snapshot_tree(project.root())?,
    );
    assert_eq!(
        lockfile_before,
        lockfile(project.root())?,
        "`{typed}` with a cargo that cannot run must leave Cargo.lock as it was"
    );
    Ok(())
}

/// The global `ritual`, run in a project with a cargo that cannot run, used
/// to take the directory for one no project owns and scaffold there: `create
/// lint` a crate of its own and `new demo` a project of its own, both inside
/// the project. Each refuses instead, naming the failure.
#[test]
fn inside_a_project_the_global_create_and_new_name_the_failure_and_write_nothing() -> TestOutcome {
    in_checkout(|checkout| {
        let working_dir = TempDir::new("cannot-run-inside-a-project")?;
        let project = Project::scaffold(checkout, working_dir.path(), "demo", &[])?;
        let stub = CargoThatCannotRun::new("cannot-run-inside-a-project")?;

        for arguments in [["create", "lint"], ["new", "demo"]] {
            assert_refused_and_the_project_left_alone(
                &stub,
                ritual_binary(),
                &project,
                &arguments,
            )?;
        }
        assert!(
            !project.root().join("lint").exists(),
            "`create lint` made no directory in the project"
        );
        assert!(
            !project.root().join("demo").exists(),
            "`new demo` made no directory in the project"
        );
        Ok(())
    })
}

/// Where there is no project at all, `create lint` and `new demo` used to
/// read a cargo that cannot run as "no project here", the one place they
/// scaffold. They refuse instead: nothing has said there is no project.
#[test]
fn with_no_project_above_the_global_create_and_new_refuse_rather_than_scaffold() -> TestOutcome {
    let empty = TempDir::new("cannot-run-no-project")?;
    let stub = CargoThatCannotRun::new("cannot-run-no-project")?;

    for arguments in [["create", "lint"], ["new", "demo"]] {
        let typed = arguments.join(" ");
        let result = stub.run(ritual_binary(), empty.path(), &arguments)?;

        assert_refused_naming_the_cargo_failure(&result, "ritual", &typed);
        assert!(
            snapshot_tree(empty.path())?.is_empty(),
            "`{typed}` with a cargo that cannot run must write nothing"
        );
    }
    Ok(())
}

/// A project's own command line, run directly with a cargo that cannot run,
/// used to misreport the failure: `create lint` read the project as one no
/// command line owns, and `remove hello` said the project was not its own.
/// Both name the failure instead, and leave the project as it was.
#[test]
fn the_projects_own_create_and_remove_name_the_failure_and_write_nothing() -> TestOutcome {
    in_checkout(|checkout| {
        let working_dir = TempDir::new("cannot-run-own-command-line")?;
        let project = Project::scaffold(checkout, working_dir.path(), "demo", &[])?;
        let binary = project.build()?;
        run_binary(&binary, project.root(), &["create", "hello"])?
            .expect_success("`create hello` with the real cargo, so there is a task to remove");
        let stub = CargoThatCannotRun::new("cannot-run-own-command-line")?;

        for arguments in [["create", "lint"], ["remove", "hello"]] {
            assert_refused_and_the_project_left_alone(&stub, &binary, &project, &arguments)?;
        }
        Ok(())
    })
}

/// With the real Cargo and no project above, Cargo's "no project here" is
/// read as it was: `create lint` makes a crate of its own, `new demo` a
/// project of its own, and `remove lint` refuses with the command to run in
/// a project.
#[test]
fn with_the_real_cargo_and_no_project_above_each_command_behaves_as_before() -> TestOutcome {
    in_checkout(|checkout| {
        let empty = TempDir::new("real-cargo-no-project")?;
        let source = checkout.path_argument()?;

        run_ritual(empty.path(), &["create", "lint", "--path", source])?
            .expect_success("`ritual create lint` with no project above");
        assert_eq!(
            files_in(&empty.path().join("lint"))?,
            ["Cargo.toml", "src/lib.rs"]
        );

        run_ritual(empty.path(), &["new", "demo", "--path", source])?
            .expect_success("`ritual new demo` with no project above");
        Project::open(&empty.path().join("demo"))?;

        let removed = run_ritual(empty.path(), &["remove", "lint"])?;
        removed.expect_failure("`ritual remove lint` with no project above");
        assert_eq!(
            removed.sole_line_prefixed_with("ritual"),
            "`remove` works inside the project this command line belongs to; in your project, \
             run `cargo ritual remove lint` (or `cargo <name> ritual remove lint` if it was made \
             with `--cli <name>`)"
        );
        Ok(())
    })
}
