//! `remove` deletes a ritual's directory only when the crate the key imports
//! is private, and reads that from the imported package's own `publish`,
//! never from a neighbour's: not from a crate around it or inside it, not
//! from one it depends on or one that depends on it, not from another
//! package of the same name. Keeping a crate changes nothing `remove` did
//! before for a crate outside the workspace, and a kept crate that would
//! leave the workspace unloadable is refused and put back.

mod support;

use std::path::Path;

use support::removal::{assert_remove_is_refused_and_writes_nothing, exists, members_of};
use support::task_sources::{task_output, write_path_task};
use support::{
    Checkout, Outcome, Project, TempDir, TestOutcome, assert_trees_identical, crates, git,
    in_checkout, manifest, run_ritual, snapshot_tree,
};

/// The kept line for `relative` when the import was all that made it a
/// workspace member.
fn kept_and_no_longer_a_member(relative: &str) -> String {
    format!(
        "kept {relative}: it is shared (its publish is not false), so it is the product's; it \
         is no longer a workspace member, so name it in [workspace] members or exclude to build \
         it on its own, or delete it by hand if nothing ships it"
    )
}

/// Marks the crate at `directory` private: `publish = false` in its
/// `[package]`.
fn make_private(directory: &Path) -> TestOutcome {
    manifest::edit(&directory.join("Cargo.toml"), |document| {
        document["package"]["publish"] = toml_edit::value(false);
        Ok(())
    })
}

/// Imports the crate at `relative`, a path from the project's root, by path.
fn import(project: &Project, crate_name: &str, relative: &str) -> TestOutcome {
    project
        .run_cli(&["import", crate_name, "--path", relative])?
        .expect_success(&format!("`import {crate_name} --path {relative}`"));
    Ok(())
}

/// A shared crate whose directory holds a private ritual of its own: keeping
/// the shared one leaves the private one in place and working, and removing
/// the private one deletes it alone, not the crate around it.
#[test]
fn a_shared_crate_holding_a_private_ritual_keeps_it_and_each_goes_its_own_way() -> TestOutcome {
    in_checkout(|checkout| {
        let working_dir = TempDir::new("remove-shared-around-private")?;
        let project = Project::scaffold(checkout, working_dir.path(), "demo", &[])?;
        let shared = project.root().join("lints/greet");
        let private = shared.join("inner");
        write_path_task(&shared, checkout, "greet", "0.1.0")?;
        write_path_task(&private, checkout, "inner", "0.1.0")?;
        make_private(&private)?;
        import(&project, "greet", "lints/greet")?;
        import(&project, "inner", "lints/greet/inner")?;
        git::init_and_commit_everything(project.root())?;
        let shared_before = snapshot_tree(&shared)?;

        let kept = project.run_cli(&["remove", "greet"])?;

        kept.expect_success("`remove greet`, a shared crate holding a private one");
        assert_eq!(
            kept.stdout,
            format!(
                "updated ritual/Cargo.toml\n\
                 updated ritual/src/main.rs (tasks: ritual, inner)\n{}\n",
                kept_and_no_longer_a_member("lints/greet")
            )
        );
        assert_trees_identical(
            "keeping the shared crate leaves everything under it, the private one included",
            &shared_before,
            &snapshot_tree(&shared)?,
        );
        let ran = project.run_cli(&["inner"])?;
        ran.expect_success("the private ritual inside the kept crate, after `remove greet`");
        assert!(ran.stdout.contains(&task_output("inner", "0.1.0")));

        let deleted = project.run_cli(&["remove", "inner"])?;

        deleted.expect_success("`remove inner`, a private ritual inside a shared crate");
        assert_eq!(
            deleted.stdout,
            "updated ritual/Cargo.toml\nupdated ritual/src/main.rs (tasks: ritual)\n\
             deleted lints/greet/inner\n"
        );
        assert!(!exists(&private));
        assert!(
            shared.join("Cargo.toml").is_file() && shared.join("src/lib.rs").is_file(),
            "deleting the private ritual must leave the shared crate around it"
        );
        project.build()?;
        Ok(())
    })
}

/// A private ritual a shared crate depends on is still refused, as any
/// directory another crate needs is: the shared crate's publish is not the
/// private ritual's. The shared crate is then kept, and the private ritual
/// with it.
#[test]
fn a_private_ritual_a_shared_crate_depends_on_is_refused_and_the_shared_crate_kept() -> TestOutcome
{
    in_checkout(|checkout| {
        let working_dir = TempDir::new("remove-private-under-shared")?;
        let project = Project::scaffold(checkout, working_dir.path(), "demo", &[])?;
        project
            .alias(&["create", "helper"])?
            .expect_success("`cargo ritual create helper`");
        let shared = project.root().join("lints/greet");
        write_path_task(&shared, checkout, "greet", "0.1.0")?;
        manifest::edit(&shared.join("Cargo.toml"), |document| {
            manifest::add_path_dependency(
                document,
                &["dependencies"],
                "helper",
                "../../.rituals/helper",
            )
        })?;
        import(&project, "greet", "lints/greet")?;
        git::init_and_commit_everything(project.root())?;

        assert_remove_is_refused_and_writes_nothing(
            &project,
            "helper",
            &["refusing to remove `helper`: .rituals/helper is also used by `greet`"],
        )?;

        let kept = project.run_cli(&["remove", "greet"])?;
        kept.expect_success("`remove greet`, a shared crate depending on a private ritual");
        assert_eq!(
            kept.stdout,
            format!(
                "updated ritual/Cargo.toml\n\
                 updated ritual/src/main.rs (tasks: ritual, helper)\n{}\n",
                kept_and_no_longer_a_member("lints/greet")
            )
        );
        assert!(exists(&project.root().join(".rituals/helper/Cargo.toml")));
        assert_eq!(members_of(&project)?, ["ritual", ".rituals/helper"]);
        project.build()?;
        Ok(())
    })
}

/// A project importing `greet` from `lints/greet`, at version 0.2.0, private
/// when `imported_is_private`, beside a second package also called `greet`,
/// at 0.1.0 and of the other audience, outside the workspace in `aside/`,
/// which a member `worker` depends on under another key. Cargo lists
/// packages by name and then version, so the other `greet` comes first, and
/// a lookup by name would find it. Committed, so a deletion meets every
/// check.
fn importing_greet_beside_another_greet(
    checkout: &Checkout,
    working_dir: &TempDir,
    imported_is_private: bool,
) -> Outcome<Project> {
    let project = Project::scaffold(checkout, working_dir.path(), "demo", &[])?;
    let imported = project.root().join("lints/greet");
    let other = working_dir.path().join("aside/greet");
    write_path_task(&imported, checkout, "greet", "0.2.0")?;
    write_path_task(&other, checkout, "greet", "0.1.0")?;
    make_private(if imported_is_private {
        &imported
    } else {
        &other
    })?;
    let other_path = other
        .to_str()
        .ok_or("the scratch directory's path is UTF-8")?;
    crates::write_crate(
        &project.root().join("worker"),
        &format!(
            "[package]\nname = \"worker\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
             publish = false\n\n[dependencies]\n\
             other-greet = {{ package = \"greet\", path = {other_path:?} }}\n"
        ),
        "//! A member that depends on the other `greet`.\n",
    )?;
    manifest::edit(&project.workspace_manifest_path(), |document| {
        manifest::push_member(document, "worker")
    })?;
    import(&project, "greet", "lints/greet")?;
    git::init_and_commit_everything(project.root())?;
    Ok(project)
}

#[test]
fn a_private_import_is_deleted_whatever_another_package_of_its_name_says() -> TestOutcome {
    in_checkout(|checkout| {
        let working_dir = TempDir::new("remove-private-beside-a-shared-namesake")?;
        let project = importing_greet_beside_another_greet(checkout, &working_dir, true)?;

        let removed = project.run_cli(&["remove", "greet"])?;

        removed.expect_success("`remove greet`, private, beside a shared `greet`");
        assert_eq!(
            removed.stdout,
            "updated ritual/Cargo.toml\nupdated ritual/src/main.rs (tasks: ritual)\n\
             deleted lints/greet\n"
        );
        assert!(exists(&working_dir.path().join("aside/greet/Cargo.toml")));
        Ok(())
    })
}

#[test]
fn a_shared_import_is_kept_whatever_another_package_of_its_name_says() -> TestOutcome {
    in_checkout(|checkout| {
        let working_dir = TempDir::new("remove-shared-beside-a-private-namesake")?;
        let project = importing_greet_beside_another_greet(checkout, &working_dir, false)?;

        let removed = project.run_cli(&["remove", "greet"])?;

        removed.expect_success("`remove greet`, shared, beside a private `greet`");
        assert_eq!(
            removed.stdout,
            format!(
                "updated ritual/Cargo.toml\nupdated ritual/src/main.rs (tasks: ritual)\n{}\n",
                kept_and_no_longer_a_member("lints/greet")
            )
        );
        assert!(exists(&project.root().join("lints/greet/Cargo.toml")));
        Ok(())
    })
}

/// A crate outside the workspace is not a member, shared or private, and
/// `remove` says and does the same for both: it drops the import, prints no
/// line about the directory, and leaves it exactly as it was.
#[test]
fn a_crate_outside_the_workspace_is_left_alone_and_unmentioned_shared_or_private() -> TestOutcome {
    for (audience, flags) in [("private", &[][..]), ("public", &["--public"][..])] {
        in_checkout(|checkout| {
            let working_dir = TempDir::new(&format!("remove-outside-{audience}"))?;
            let work = working_dir.path().join("work");
            std::fs::create_dir(&work)?;
            let project = Project::scaffold(checkout, &work, "demo", &[])?;
            let external = working_dir.path().join("external");
            std::fs::create_dir(&external)?;
            let mut arguments = vec!["create", "chore", "--path", checkout.path_argument()?];
            arguments.extend_from_slice(flags);
            run_ritual(&external, &arguments)?.expect_success(&format!(
                "`ritual create chore` for a {audience} crate outside the project"
            ));
            let crate_dir = external.join("chore");
            project.mount(&crate_dir, "chore", "chore")?;
            project
                .alias(&["regenerate"])?
                .expect_success("`cargo ritual regenerate` after importing chore");
            let crate_before = snapshot_tree(&crate_dir)?;

            let removed = project.run_cli(&["remove", "chore"])?;

            removed.expect_success(&format!(
                "`remove chore`, {audience}, outside the workspace"
            ));
            assert_eq!(
                removed.stdout,
                "updated ritual/Cargo.toml\nupdated ritual/src/main.rs (tasks: ritual)\n",
                "a {audience} crate outside the workspace"
            );
            assert_trees_identical(
                &format!("`remove` must leave a {audience} crate outside the workspace alone"),
                &crate_before,
                &snapshot_tree(&crate_dir)?,
            );
            Ok(())
        })?;
    }
    Ok(())
}

/// A shared crate that `default-members` names but only the import made a
/// member would leave `default-members` naming a crate that is not one, a
/// workspace Cargo refuses to load. `remove` finds that when it reads the
/// project back, and puts everything back as it was.
#[test]
fn a_kept_crate_default_members_would_name_outside_the_workspace_is_put_back() -> TestOutcome {
    in_checkout(|checkout| {
        let working_dir = TempDir::new("remove-shared-default-member")?;
        let project = Project::scaffold(checkout, working_dir.path(), "demo", &[])?;
        write_path_task(
            &project.root().join("lints/greet"),
            checkout,
            "greet",
            "0.1.0",
        )?;
        import(&project, "greet", "lints/greet")?;
        manifest::edit(&project.workspace_manifest_path(), |document| {
            document["workspace"]["default-members"] =
                toml_edit::value(toml_edit::Array::from_iter(["ritual", "lints/greet"]));
            Ok(())
        })?;
        project.build()?;

        assert_remove_is_refused_and_writes_nothing(
            &project,
            "greet",
            &[
                "is listed in default-members but is not a member",
                "put the project back as it found it",
            ],
        )?;
        Ok(())
    })
}
