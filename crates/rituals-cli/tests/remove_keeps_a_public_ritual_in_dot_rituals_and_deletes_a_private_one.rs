//! Whether `remove` deletes a ritual's directory is decided by its `publish`
//! alone, wherever it lives, `.rituals/` included. A ritual `create` made
//! with `--public` is shared: `remove` takes out its import, and keeps its
//! directory and its `members` entry, and says so. A private one is deleted,
//! with the same report as ever.
//!
//! Both fixtures are committed to git first, as a person would have them.

mod support;

use support::removal::{exists, members_of, project_with_a_committed_created_task};
use support::{Project, TempDir, TestOutcome, assert_trees_identical, in_checkout, manifest};

/// `greet`'s `tasks` entry and dependency line are gone.
#[track_caller]
fn assert_the_import_is_gone(project: &Project) -> TestOutcome {
    let cli_manifest = project.cli_manifest()?;
    assert_eq!(manifest::tasks(&cli_manifest)?, ["ritual"]);
    assert!(
        manifest::lookup(&cli_manifest, &["dependencies", "greet"]).is_none(),
        "expected the `greet` dependency line to be gone; manifest was:\n{cli_manifest}"
    );
    Ok(())
}

#[test]
fn a_public_ritual_in_dot_rituals_keeps_its_directory_and_its_membership() -> TestOutcome {
    in_checkout(|checkout| {
        let working_dir = TempDir::new("remove-public-in-dot-rituals")?;
        let project = Project::scaffold(checkout, working_dir.path(), "demo", &[])?;
        project
            .alias(&["create", "greet", "--public"])?
            .expect_success("`cargo ritual create greet --public`");
        support::git::init_and_commit_everything(project.root())?;
        let crate_dir = project.root().join(".rituals/greet");
        let crate_before = support::snapshot_tree(&crate_dir)?;

        let removed = project.run_cli(&["remove", "greet"])?;

        removed.expect_success("`remove greet`, a public ritual in .rituals/greet");
        assert_eq!(
            removed.stdout,
            "updated ritual/Cargo.toml\n\
             updated ritual/src/main.rs (tasks: ritual)\n\
             kept .rituals/greet: it is shared (its publish is not false), so it is the \
             product's; delete it by hand if nothing ships it\n"
        );
        assert_trees_identical(
            "`remove` must keep a public ritual's directory exactly as it was",
            &crate_before,
            &support::snapshot_tree(&crate_dir)?,
        );
        assert_eq!(members_of(&project)?, ["ritual", ".rituals/greet"]);
        assert_the_import_is_gone(&project)?;
        project.build()?;

        let regenerated = project.run_cli(&["regenerate"])?;
        regenerated.expect_success("`regenerate` after removing a public ritual");
        assert!(
            regenerated.stdout.contains("already up to date"),
            "expected `regenerate` to find nothing to change; stdout was:\n{}",
            regenerated.stdout
        );
        Ok(())
    })
}

#[test]
fn a_private_ritual_in_dot_rituals_is_deleted_as_it_always_was() -> TestOutcome {
    in_checkout(|checkout| {
        let working_dir = TempDir::new("remove-private-in-dot-rituals")?;
        let project = project_with_a_committed_created_task(checkout, &working_dir, "greet")?;

        let removed = project.run_cli(&["remove", "greet"])?;

        removed.expect_success("`remove greet`, a private ritual in .rituals/greet");
        assert_eq!(
            removed.stdout,
            "updated ritual/Cargo.toml\n\
             updated ritual/src/main.rs (tasks: ritual)\n\
             updated Cargo.toml\n\
             deleted .rituals/greet\n"
        );
        assert!(!exists(&project.root().join(".rituals/greet")));
        assert_eq!(members_of(&project)?, ["ritual"]);
        assert_the_import_is_gone(&project)?;
        project.build()?;
        Ok(())
    })
}
