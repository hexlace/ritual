//! `remove` keeps a shared ritual's directory, and its report says whether
//! the crate is still a workspace member once the import is gone.
//!
//! Cargo makes a path dependency inside the workspace root a member on its
//! own, so a crate imported with `--path` and named nowhere else is a member
//! only because the command line depends on it. Taking that dependency out
//! ends its membership, and Cargo then refuses to read the crate on its own.
//! `remove` writes no `members` entry the import never wrote; it says so, and
//! what to do. A crate something else makes a member stays one, and the line
//! says nothing of membership.
//!
//! Each fixture is a shared ritual, with no `publish` key, at `lints/greet`.
//! None is a git repository: nothing is deleted, so nothing asks git whether
//! it could give anything back.

mod support;

use support::removal::{assert_cargo_refuses_it_alone, cargo_counts_a_member, members_of};
use support::task_sources::write_path_task;
use support::{Checkout, Outcome, Project, TempDir, TestOutcome, crates, in_checkout, manifest};

const DIRECTORY: &str = "lints/greet";

/// What `remove greet` prints for a shared `lints/greet` that stays a
/// workspace member.
const STILL_A_MEMBER: &str = "updated ritual/Cargo.toml\n\
                              updated ritual/src/main.rs (tasks: ritual)\n\
                              kept lints/greet: it is shared (its publish is not false), so it \
                              is the product's; delete it by hand if nothing ships it\n";

/// A project that imports the shared ritual `greet` from `lints/greet` with
/// `import --path`, after `arrange` has had its say on the workspace.
fn importing_a_shared_ritual(
    checkout: &Checkout,
    working_dir: &TempDir,
    arrange: impl FnOnce(&Project) -> TestOutcome,
) -> Outcome<Project> {
    let project = Project::scaffold(checkout, working_dir.path(), "demo", &[])?;
    write_path_task(&project.root().join(DIRECTORY), checkout, "greet", "0.1.0")?;
    arrange(&project)?;
    project
        .run_cli(&["import", "greet", "--path", DIRECTORY])?
        .expect_success("`import greet --path lints/greet`");
    assert!(
        cargo_counts_a_member(&project, DIRECTORY)?,
        "fixture precondition: the imported crate is a workspace member"
    );
    Ok(project)
}

/// Runs `remove greet`, asserts it printed exactly `expected` and kept every
/// file of `lints/greet`, and that the import is gone from `tasks` and the
/// dependencies.
#[track_caller]
fn assert_removed_and_kept(project: &Project, expected: &str) -> TestOutcome {
    let crate_before = support::snapshot_tree(&project.root().join(DIRECTORY))?;

    let removed = project.run_cli(&["remove", "greet"])?;

    removed.expect_success("`remove greet`, a shared ritual in lints/greet");
    assert_eq!(removed.stdout, expected);
    support::assert_trees_identical(
        "`remove` must keep a shared ritual's directory exactly as it was",
        &crate_before,
        &support::snapshot_tree(&project.root().join(DIRECTORY))?,
    );
    let cli_manifest = project.cli_manifest()?;
    assert_eq!(manifest::tasks(&cli_manifest)?, ["ritual"]);
    assert!(
        manifest::lookup(&cli_manifest, &["dependencies", "greet"]).is_none(),
        "expected the `greet` dependency line to be gone; manifest was:\n{cli_manifest}"
    );
    Ok(())
}

/// The import alone made `lints/greet` a member: after `remove` it is not
/// one, Cargo refuses it on its own, and the line says both. Naming it in
/// `[workspace] members`, as the line says, makes it build again.
#[test]
fn a_crate_that_was_a_member_only_through_the_import_is_said_to_be_one_no_longer() -> TestOutcome {
    in_checkout(|checkout| {
        let working_dir = TempDir::new("remove-shared-member-through-import")?;
        let project = importing_a_shared_ritual(checkout, &working_dir, |_| Ok(()))?;
        let members_before = members_of(&project)?;

        assert_removed_and_kept(
            &project,
            "updated ritual/Cargo.toml\n\
             updated ritual/src/main.rs (tasks: ritual)\n\
             kept lints/greet: it is shared (its publish is not false), so it is the product's; \
             it is no longer a workspace member, so name it in [workspace] members or exclude \
             to build it on its own, or delete it by hand if nothing ships it\n",
        )?;

        assert_eq!(
            members_of(&project)?,
            members_before,
            "`remove` writes no `members` entry the import never wrote"
        );
        assert!(!cargo_counts_a_member(&project, DIRECTORY)?);
        assert_cargo_refuses_it_alone(&project.root().join(DIRECTORY))?;

        manifest::edit(&project.workspace_manifest_path(), |document| {
            manifest::push_member(document, DIRECTORY)
        })?;
        support::process::cargo_query(
            &project.root().join(DIRECTORY),
            &["metadata", "--no-deps", "--format-version", "1"],
        )?
        .expect_success("`cargo metadata` in lints/greet once members names it");
        project.build()?;
        Ok(())
    })
}

/// A crate `[workspace] members` names keeps its entry and stays a member.
#[test]
fn a_crate_named_in_members_stays_a_member_and_the_line_says_nothing_of_it() -> TestOutcome {
    in_checkout(|checkout| {
        let working_dir = TempDir::new("remove-shared-named-member")?;
        let project = importing_a_shared_ritual(checkout, &working_dir, |project| {
            manifest::edit(&project.workspace_manifest_path(), |document| {
                manifest::push_member(document, DIRECTORY)
            })
        })?;

        assert_removed_and_kept(&project, STILL_A_MEMBER)?;

        assert_eq!(members_of(&project)?, ["ritual", DIRECTORY]);
        assert!(cargo_counts_a_member(&project, DIRECTORY)?);
        project.build()?;
        Ok(())
    })
}

/// A glob in `[workspace] members` that matches the crate keeps it a member.
#[test]
fn a_crate_a_members_glob_matches_stays_a_member() -> TestOutcome {
    in_checkout(|checkout| {
        let working_dir = TempDir::new("remove-shared-glob-member")?;
        let project = importing_a_shared_ritual(checkout, &working_dir, |project| {
            manifest::edit(&project.workspace_manifest_path(), |document| {
                manifest::push_member(document, "lints/*")
            })
        })?;

        assert_removed_and_kept(&project, STILL_A_MEMBER)?;

        assert!(cargo_counts_a_member(&project, DIRECTORY)?);
        project.build()?;
        Ok(())
    })
}

/// Another member's path dependency keeps the crate a member, and is no
/// reason to refuse: nothing that crate reads is deleted.
#[test]
fn a_crate_another_member_depends_on_stays_a_member() -> TestOutcome {
    in_checkout(|checkout| {
        let working_dir = TempDir::new("remove-shared-dependency-member")?;
        let project = importing_a_shared_ritual(checkout, &working_dir, |project| {
            crates::write_crate(
                &project.root().join("worker"),
                "[package]\nname = \"worker\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
                 publish = false\n\n[dependencies]\ngreet = { path = \"../lints/greet\" }\n",
                "//! A member that depends on the shared ritual.\n",
            )?;
            manifest::edit(&project.workspace_manifest_path(), |document| {
                manifest::push_member(document, "worker")
            })
        })?;

        assert_removed_and_kept(&project, STILL_A_MEMBER)?;

        assert!(cargo_counts_a_member(&project, DIRECTORY)?);
        project.build()?;
        Ok(())
    })
}
