//! A dependency's path that climbs all the way to the filesystem root,
//! written absolute instead.

use rituals::Failure;
use toml_edit::{Item, Value};

use super::Manifest;
use crate::generated_file::TaskKey;
use crate::paths::absolute_in_place_of_a_climb_to_the_root;

impl Manifest {
    /// Writes the `path` of the dependency `key` in `[dependencies]` as an
    /// absolute path when, read from this manifest's directory, it climbs
    /// all the way to the filesystem root, and leaves every other path as it
    /// is written.
    ///
    /// This is for a dependency `cargo add --path` has just written, which
    /// spells the shortest relative path from this manifest to the crate:
    /// when the two share nothing below the root, that is a run of `..`s up
    /// to `/` and the whole path back down, which resolves but which no
    /// reviewer can read. [`absolute_in_place_of_a_climb_to_the_root`]
    /// decides, and the absolute path names the same directory Cargo
    /// resolved. Only the value changes: the key, the other fields and the
    /// formatting around the value stay as they were, so the change is the
    /// path alone in a diff.
    ///
    /// A dependency with no `path`, from a registry or git, or with one that
    /// is not a string, has nothing to write and is left as it is.
    ///
    /// # Examples
    ///
    /// The path `cargo add --path /opt/lint` writes from a project that
    /// shares nothing with `/opt` but the root:
    ///
    /// ```
    /// use rituals::Name;
    /// use rituals_compose::generated_file::TaskKey;
    /// use rituals_compose::manifest::Manifest;
    /// use rituals_compose::rollback::{self, Wording};
    ///
    /// # let directory = std::env::temp_dir()
    /// #     .join(format!("rituals-compose-doctest-root-climb-{}", std::process::id()));
    /// # std::fs::create_dir_all(&directory)?;
    /// # let directory = directory.canonicalize()?;
    /// let manifest_path = directory.join("Cargo.toml");
    /// let climb_to_the_root: String = directory.components().skip(1).map(|_| "../").collect();
    /// std::fs::write(
    ///     &manifest_path,
    ///     format!("[dependencies]\nlint = {{ path = \"{climb_to_the_root}opt/lint\" }}\n"),
    /// )?;
    /// let mut manifest = Manifest::read(&manifest_path)?;
    ///
    /// let key = TaskKey::new(Name::new("lint")?)?;
    /// manifest.write_a_path_that_climbs_to_the_root_absolute(&key)?;
    /// let wording = Wording::project(&directory, "running `cargo ritual import lint` again");
    /// rollback::attempt(wording, |changes| manifest.write(changes))?;
    ///
    /// let on_disk = std::fs::read_to_string(&manifest_path)?;
    /// assert_eq!(on_disk, "[dependencies]\nlint = { path = \"/opt/lint\" }\n");
    /// # std::fs::remove_dir_all(&directory)?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns a [`Failure`] naming [`Manifest::path`] when there is no
    /// `[dependencies]` entry `key`, leaving the document as it was.
    ///
    /// # Panics
    ///
    /// Panics if this manifest was read from a relative path, which gives its
    /// paths no root to climb to.
    pub fn write_a_path_that_climbs_to_the_root_absolute(
        &mut self,
        key: &TaskKey,
    ) -> Result<(), Failure> {
        let directory = self.directory();
        let manifest_path = self.path.display().to_string();
        let declaration = self
            .document
            .get_mut("dependencies")
            .and_then(Item::as_table_like_mut)
            .and_then(|dependencies| dependencies.get_mut(key.as_str()))
            .ok_or_else(|| {
                Failure::new(format!(
                    "{manifest_path} has no dependency `{key}` in [dependencies]"
                ))
            })?;
        let Some(path) = declaration
            .as_table_like_mut()
            .and_then(|declaration| declaration.get_mut("path"))
            .and_then(Item::as_value_mut)
        else {
            return Ok(());
        };
        let Some(written) = path.as_str() else {
            return Ok(());
        };
        let Some(absolute) =
            absolute_in_place_of_a_climb_to_the_root(&directory, std::path::Path::new(written))
        else {
            return Ok(());
        };

        let decor = path.decor().clone();
        *path = Value::from(absolute.display().to_string());
        *path.decor_mut() = decor;
        assert_eq!(
            path.as_str().map(std::path::Path::new),
            Some(absolute.as_path()),
            "the path just written is the absolute one"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rituals::Name;

    use super::Manifest;
    use crate::generated_file::TaskKey;
    use crate::test_support::{ScratchDir, TestOutcome};

    /// The `../` that climb from `directory`, an absolute directory, to the
    /// root: one for each of its components below the root.
    fn climbs_to_the_root(directory: &Path) -> String {
        directory.components().skip(1).map(|_| "../").collect()
    }

    /// The manifest holding `content`, in a scratch directory, once
    /// [`Manifest::write_a_path_that_climbs_to_the_root_absolute`] has been
    /// asked about `key`, rendered; `{climb}` in `content` stands for the
    /// `../` that climb from that directory to the root.
    fn rendered_after(
        tag: &str,
        content: &str,
        key: &str,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let scratch = ScratchDir::new(tag)?;
        let directory = scratch.path().canonicalize()?;
        let path = directory.join("Cargo.toml");
        std::fs::write(
            &path,
            content.replace("{climb}", &climbs_to_the_root(&directory)),
        )?;
        let mut manifest = Manifest::read(&path)?;

        manifest.write_a_path_that_climbs_to_the_root_absolute(&TaskKey::new(Name::new(key)?)?)?;

        Ok(manifest.document.to_string())
    }

    /// The dependency `cargo add --path --rename` writes, with a climb to
    /// the root in it: only the path changes, to the absolute one, and the
    /// version and package beside it, and the comment after it, stay.
    #[test]
    fn a_path_that_climbs_to_the_root_is_written_absolute_and_nothing_else_changes() -> TestOutcome
    {
        let rendered = rendered_after(
            "root-climb-written",
            "[dependencies]\n\
             rituals = \"0.3\"\n\
             hail = { version = \"0.1.0\", path = \"{climb}opt/greeter\", package = \"greeter\" } \
             # kept\n",
            "hail",
        )?;

        assert_eq!(
            rendered,
            "[dependencies]\n\
             rituals = \"0.3\"\n\
             hail = { version = \"0.1.0\", path = \"/opt/greeter\", package = \"greeter\" } \
             # kept\n"
        );
        Ok(())
    }

    /// A dependency table written as its own `[dependencies.<key>]` header
    /// is the same dependency to Cargo, so its path is read and written the
    /// same way, and the spacing and comment a person put around the value
    /// stay where they were.
    #[test]
    fn a_dependency_written_as_its_own_table_is_written_absolute_too() -> TestOutcome {
        let rendered = rendered_after(
            "root-climb-table",
            "[dependencies.hail]\npath =  \"{climb}opt/greeter\"  # the greeter\n",
            "hail",
        )?;

        assert_eq!(
            rendered,
            "[dependencies.hail]\npath =  \"/opt/greeter\"  # the greeter\n"
        );
        Ok(())
    }

    #[test]
    fn a_path_that_stays_below_the_root_is_left_as_cargo_wrote_it() -> TestOutcome {
        let content = "[dependencies]\nhail = { version = \"0.1.0\", path = \"../greeter\" }\n";
        let rendered = rendered_after("root-climb-sibling", content, "hail")?;

        assert_eq!(rendered, content);
        Ok(())
    }

    /// One `..` short of the root is a path that still shares a directory
    /// with the manifest, so it stays relative.
    #[test]
    fn a_path_one_step_short_of_the_root_is_left_as_it_is() -> TestOutcome {
        let scratch = ScratchDir::new("root-climb-one-short")?;
        let directory = scratch.path().canonicalize()?;
        let one_short = climbs_to_the_root(&directory)
            .strip_prefix("../")
            .ok_or("a scratch directory is below the root")?
            .to_string();
        let first = directory
            .components()
            .nth(1)
            .ok_or("a scratch directory has a first component")?
            .as_os_str()
            .to_string_lossy()
            .into_owned();
        let content =
            format!("[dependencies]\nhail = {{ path = \"{one_short}{first}/elsewhere\" }}\n");
        let path = directory.join("Cargo.toml");
        std::fs::write(&path, &content)?;
        let mut manifest = Manifest::read(&path)?;

        manifest
            .write_a_path_that_climbs_to_the_root_absolute(&TaskKey::new(Name::new("hail")?)?)?;

        assert_eq!(manifest.document.to_string(), content);
        Ok(())
    }

    /// A registry or git dependency, or a `path` that is not a string, has
    /// nothing to write.
    #[test]
    fn a_dependency_with_no_string_path_is_left_as_it_is() -> TestOutcome {
        for content in [
            "[dependencies]\nhail = \"0.1.0\"\n",
            "[dependencies]\nhail = { git = \"https://example.com/g.git\" }\n",
            "[dependencies]\nhail = { path = 3 }\n",
        ] {
            let rendered = rendered_after("root-climb-no-path", content, "hail")?;
            assert_eq!(rendered, content);
        }
        Ok(())
    }

    #[test]
    fn a_missing_dependency_is_refused_and_the_manifest_is_left_as_it_was() -> TestOutcome {
        let scratch = ScratchDir::new("root-climb-missing")?;
        let path = scratch.path().join("Cargo.toml");
        let content = "[dependencies]\nother = { path = \"../other\" }\n";
        std::fs::write(&path, content)?;
        let mut manifest = Manifest::read(&path)?;

        let refused = manifest
            .write_a_path_that_climbs_to_the_root_absolute(&TaskKey::new(Name::new("hail")?)?)
            .err()
            .ok_or("expected a dependency that is not there to be refused")?;

        assert_eq!(
            refused.to_string(),
            format!(
                "{} has no dependency `hail` in [dependencies]",
                path.display()
            )
        );
        assert_eq!(manifest.document.to_string(), content);
        Ok(())
    }
}
