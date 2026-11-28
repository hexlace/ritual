//! A shared ritual lives where the repository's product keeps it. A
//! repository whose product is task crates keeps each where its own layout
//! puts it, here `lints/greet`, and runs it on itself the way any other
//! project would: `import --path lints/greet`. Nothing moves it into
//! `.rituals/`, and `import`, the command it adds and `regenerate` all read it
//! in place. `remove` leaving its directory comes with 0.3 (#61), so it isn't
//! told here.
//!
//! `greet` has no `publish` key, so Cargo reads it as shared: the case
//! "Where rituals live" in the readme leaves to the product's layout.

mod support;

use support::task_sources::{task_output, write_path_task};
use support::{Project, TempDir, TestOutcome, in_checkout, manifest};

const CRATE: &str = "greet";
const VERSION: &str = "0.1.0";

#[test]
fn a_shared_ritual_outside_dot_rituals_imports_runs_and_regenerates_in_place() -> TestOutcome {
    in_checkout(|checkout| {
        let working_dir = TempDir::new("shared-ritual-in-place")?;
        let project = Project::scaffold(checkout, working_dir.path(), "demo", &[])?;
        let task_dir = project.root().join("lints").join(CRATE);
        write_path_task(&task_dir, checkout, CRATE, VERSION)?;
        assert!(
            manifest::read(&task_dir.join("Cargo.toml"))?
                .as_table()
                .get("package")
                .and_then(|package| package.get("publish"))
                .is_none(),
            "this story's ritual is shared: its manifest names no `publish` key"
        );

        project
            .run_cli(&["import", CRATE, "--path", "lints/greet"])?
            .expect_success("`import greet --path lints/greet`, from the project's root");

        let cli_manifest = project.cli_manifest()?;
        let path =
            manifest::dependency_path(&cli_manifest, &["dependencies"], CRATE).map(str::to_owned);
        assert!(
            path.as_deref()
                .is_some_and(|path| path.ends_with("lints/greet")),
            "expected the dependency to point at lints/greet where it is; it was {path:?}"
        );
        assert!(
            !project.root().join(".rituals").join(CRATE).exists(),
            "the import must leave the ritual where its product keeps it, not in .rituals/"
        );

        let ran = project.run_cli(&[CRATE])?;
        ran.expect_success("the imported `greet` command, from lints/greet");
        assert!(
            ran.stdout.contains(&task_output(CRATE, VERSION)),
            "expected the ritual in lints/greet to answer; stdout was:\n{}",
            ran.stdout
        );

        let regenerated = project.run_cli(&["regenerate"])?;
        regenerated.expect_success("`regenerate`, with a ritual outside .rituals/");
        assert!(
            regenerated.stdout.contains("already up to date"),
            "expected `regenerate` to find nothing to change; stdout was:\n{}",
            regenerated.stdout
        );

        Ok(())
    })
}
