//! The resolved dependency graph, and every question this framework asks of
//! it.
//!
//! `cargo metadata --format-version 1` answers every question ritual needs
//! about a project in one call: where the workspace is, which package is
//! its composed CLI, what that package's dependencies resolve to, what each
//! of those declares about itself, and what extern-crate name rustc gives
//! each one. A manifest the graph did not load, such as a path crate behind
//! an optional dependency no feature turns on, is read by `cargo metadata
//! --no-deps` too, except where every crate Cargo reads is wanted and not
//! only the ones it lists: [`Metadata::manifests_cargo_reads`] follows path
//! dependencies through the TOML itself, since `--no-deps` refuses a crate
//! that sits under the workspace's root without being a member.

pub(crate) mod manifest_walk;
mod manifests_cargo_reads;
mod owner;
mod schema;
mod workspace_member;

use std::path::Path;

use rituals::{Failure, Name, Outcome};

use crate::cargo;
use crate::generated_file::Entry;
use crate::header::{self, Header};
use crate::rollback::Changes;
use crate::workspace::{self, Located, locate_project};

pub use owner::{Owner, whose_workspace};
pub use schema::Metadata;
pub(crate) use schema::{DepKind, Dependency, Node, NodeDependency, Package};
pub use workspace_member::WorkspaceMember;

/// A composed CLI crate, found among a workspace's members. Declared in the
/// private `crate::project` module and re-exported here, at the path a
/// caller reaches it by: only ever built by [`Metadata::locate_project`].
#[doc(inline)]
pub use crate::project::Project;
/// One key of a composed CLI's `tasks` list and what it imports. Declared in
/// the private `crate::task_imports` module and re-exported here, at the
/// path a caller reaches it by: only ever built by
/// [`Metadata::task_imports`].
#[doc(inline)]
pub use crate::task_imports::TaskImport;

/// The `cargo metadata` schema version this framework was written against.
///
/// Asked for explicitly on every call, and checked against the response, so
/// a future Cargo defaulting to a new schema fails loudly here rather than
/// silently misreading a field.
const SUPPORTED_FORMAT_VERSION: u64 = 1;

/// Runs `cargo metadata --format-version 1` in `current_dir` and parses its
/// output.
///
/// Cargo writes `Cargo.lock` here when the workspace has none, and rewrites
/// it when it is stale. A task that has to leave the project as it found it
/// when it fails fetches through [`fetch_recording`] or
/// [`fetch_in_its_own_project`] instead, which record the lockfile first.
/// This one is for a run that makes no such promise.
///
/// Invokes the cargo that launched this process, through [`cargo::command`],
/// so a nested call never uses a different cargo than the one in charge. No flags beyond
/// `--format-version 1`: `--offline` would break a project whose
/// dependencies are not yet fetched, and `--locked` would break `create`,
/// which must update the lockfile.
///
/// # Errors
///
/// Returns a [`Failure`] naming `cargo metadata`'s own stderr when the
/// subprocess could not be run or exited unsuccessfully, or one naming a
/// parse or version problem when its output is not what this framework
/// understands.
///
/// # Examples
///
/// ```no_run
/// use std::path::Path;
///
/// use rituals_compose::metadata;
///
/// // Shells out to a real `cargo metadata` and needs a workspace on disk
/// // to run against, so this example is `no_run` rather than
/// // compiled-and-executed.
/// let document = metadata::fetch(Path::new("."))?;
/// let project = document.locate_project("demo-ritual")?;
/// println!("crate manifest: {}", project.manifest_path().display());
/// # Ok::<(), rituals::Failure>(())
/// ```
pub fn fetch(current_dir: &Path) -> Result<Metadata, Failure> {
    let output = cargo::command()
        .args(["metadata", "--format-version", "1"])
        .current_dir(current_dir)
        .output()
        .map_err(|error| Failure::new("running `cargo metadata` failed").caused_by(error))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(Failure::new(format!(
            "cargo metadata failed: {}",
            stderr.trim_end()
        )));
    }

    parse(&output.stdout)
}

/// Fetches the metadata of the project `directory` is in, recording the
/// lockfile that fetch may write.
///
/// [`fetch`] for a run that promises to leave the project as it found it:
/// `cargo metadata` creates `Cargo.lock` when there is none and rewrites it
/// when it is stale, so the lockfile it would write, the one
/// [`workspace::lockfile`] finds, is recorded in
/// `changes` before the fetch, and a run that fails afterwards puts it back.
/// Taking `changes` is what makes the call impossible to make without the
/// record. A lockfile the run has recorded already keeps its first record,
/// so fetching again later in the run is the same call.
///
/// # Errors
///
/// Returns a [`Failure`] with Cargo's own words when it finds no workspace
/// for `directory`, and [`fetch`]'s own failure when `cargo metadata`
/// cannot be run, fails for another reason, or answers with something this
/// framework does not understand.
///
/// # Examples
///
/// ```no_run
/// use std::path::Path;
///
/// use rituals_compose::metadata;
/// use rituals_compose::rollback::{self, Wording};
///
/// // Shells out to a real `cargo metadata` and needs a workspace on disk
/// // to run against, so this example is `no_run`.
/// let root = Path::new("/path/to/the/workspace");
/// let wording = Wording::project(root, "running `cargo ritual remove lint` again");
/// let members = rollback::attempt(wording, |changes| {
///     let document = metadata::fetch_recording(changes, root)?;
///     // ... a refusal from here on leaves the lockfile as it was found.
///     Ok(document.member_directories().len())
/// })?;
/// println!("{members} members");
/// # Ok::<(), rituals::Failure>(())
/// ```
pub fn fetch_recording(changes: &mut Changes, directory: &Path) -> Result<Metadata, Failure> {
    let lockfile = workspace::lockfile(directory)?;
    changes.run_changing(&[lockfile.as_path()], || fetch(directory))
}

/// Refuses when Cargo finds no manifest at or above `current_dir`, so there
/// is no Cargo project there at all.
///
/// The refusal is the one a project that is not this one gets from
/// [`fetch_in_its_own_project`], which names the command to run inside the
/// right one, where Cargo's own words say what is missing and nothing about
/// what to do. It is asked with `cargo locate-project`, which writes
/// nothing, so a task asks it before its run begins, when no command has
/// run and nothing has been recorded. A manifest Cargo finds but cannot
/// place in a workspace keeps Cargo's own words, which say what is wrong with
/// it.
///
/// `command` and `arguments` are what the person typed after the binary's
/// name, such as `import` and `greeter`; the refusal hands them back as the
/// command to run in their own project. `arguments` is empty for a command
/// that takes none.
///
/// # Errors
///
/// Returns a [`Failure`] that names the command to run instead when there is
/// no Cargo manifest at or above `current_dir`, and one saying so when
/// `cargo` cannot be run at all.
///
/// # Examples
///
/// ```no_run
/// use std::path::Path;
///
/// use rituals_compose::metadata;
///
/// // Runs `cargo locate-project` against the directory on disk, so this
/// // example is `no_run`.
/// metadata::ensure_inside_a_project(Path::new("."), "import", "greeter")?;
/// # Ok::<(), rituals::Failure>(())
/// ```
pub fn ensure_inside_a_project(current_dir: &Path, command: &str, arguments: &str) -> Outcome {
    match locate_project(current_dir, false)? {
        Located::NotFound(_no_manifest) => Err(outside_its_project_refusal(command, arguments)),
        Located::Found(_manifest) => Ok(()),
    }
}

/// Fetches the metadata of the project `current_dir` is in, recording the
/// lockfile that fetch may write, and refuses unless that project is the one
/// `package_name` belongs to.
///
/// [`fetch_recording`] followed by a check that some member of the fetched
/// workspace is a package called `package_name`, for a task that runs only
/// inside its own project and promises to leave it as it found it. A task
/// asks [`ensure_inside_a_project`] first, before its run begins; called
/// where there is no project at all, this fails with Cargo's own words.
///
/// A command line is identified with its project by package name and nothing
/// more, so a project's built binary, run by hand inside another project
/// whose CLI crate has the same package name, takes that project for its own.
///
/// `command` and `arguments` are what the person typed after the binary's
/// name, such as `import` and `greeter`; the refusal hands them back as the
/// command to run in their own project.
///
/// # Errors
///
/// Returns a [`Failure`] that names the command to run instead when no
/// workspace member is called `package_name`, and [`fetch_recording`]'s own
/// failure otherwise.
///
/// # Examples
///
/// ```no_run
/// use std::path::Path;
///
/// use rituals_compose::metadata;
/// use rituals_compose::rollback::{self, Wording};
///
/// // Shells out to a real `cargo metadata` and needs a workspace on disk
/// // to run against, so this example is `no_run`.
/// let root = Path::new("/path/to/the/workspace");
/// let wording = Wording::project(root, "running `cargo ritual import greeter` again");
/// let workspace_root = rollback::attempt(wording, |changes| {
///     let document = metadata::fetch_in_its_own_project(
///         changes,
///         root,
///         "demo-ritual",
///         "import",
///         "greeter",
///     )?;
///     let project = document.locate_project("demo-ritual")?;
///     Ok(project.workspace_root().to_path_buf())
/// })?;
/// println!("workspace root: {}", workspace_root.display());
/// # Ok::<(), rituals::Failure>(())
/// ```
pub fn fetch_in_its_own_project(
    changes: &mut Changes,
    current_dir: &Path,
    package_name: &str,
    command: &str,
    arguments: &str,
) -> Result<Metadata, Failure> {
    let document = fetch_recording(changes, current_dir)?;
    document.ensure_runs_in_its_own_project(package_name, command, arguments)?;
    Ok(document)
}

/// Parses `cargo metadata --format-version 1`'s JSON output.
///
/// Split from [`fetch`] so a unit test can exercise parsing directly against
/// a committed fixture without spawning `cargo`.
///
/// # Errors
///
/// Returns a [`Failure`] when `document` is not valid JSON in the shape
/// expected, or when its `version` is not [`SUPPORTED_FORMAT_VERSION`].
pub(crate) fn parse(document: &[u8]) -> Result<Metadata, Failure> {
    let metadata: Metadata = serde_json::from_slice(document)
        .map_err(|error| Failure::new("parsing cargo metadata output failed").caused_by(error))?;

    if metadata.version != SUPPORTED_FORMAT_VERSION {
        return Err(Failure::new(format!(
            "cargo metadata returned format version {}, but this framework understands only \
             version {SUPPORTED_FORMAT_VERSION}",
            metadata.version
        )));
    }

    Ok(metadata)
}

impl Metadata {
    /// Finds the workspace member named `package_name` in this document,
    /// and its single binary target.
    ///
    /// `package_name` normally arrives through the command line a task
    /// asked to receive — `CommandLine::identity().package_name()` —
    /// rather than being read directly: `cargo metadata` walks up from the
    /// current directory to find the workspace root, and this method then
    /// identifies the caller among the workspace's members by name, so a
    /// task built with `Task::receiving_command_line` works from any
    /// subdirectory of a project.
    ///
    /// # Errors
    ///
    /// Returns a [`Failure`] naming `package_name` and the workspace root
    /// when no workspace member has that name, and one naming
    /// `package_name` when its manifest declares no `[[bin]]` target or
    /// more than one.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// use rituals_compose::metadata;
    ///
    /// // `locate_project` reads a document `fetch` already produced from a
    /// // real `cargo metadata` call, so this example stays `no_run`.
    /// let document = metadata::fetch(Path::new("."))?;
    /// let project = document.locate_project("demo-ritual")?;
    /// println!("workspace root: {}", project.workspace_root().display());
    /// # Ok::<(), rituals::Failure>(())
    /// ```
    pub fn locate_project(&self, package_name: &str) -> Result<Project<'_>, Failure> {
        crate::project::locate(self, package_name)
    }

    /// Reads `package_name`'s `[package.metadata.ritual] tasks` list from
    /// this document and resolves every name in it to an [`Entry`], in the
    /// order the manifest names them.
    ///
    /// This is a pure read: nothing is written, and each check runs only
    /// once the one before it has succeeded — `package_name` found as a
    /// workspace member with one binary target, `tasks` present and a list of
    /// strings, each name valid and one the generated file compiles with, no
    /// duplicates, a matching normal dependency present on every target, that
    /// dependency resolved, the resolved crate marked `task = true`, and that
    /// crate built on the very `rituals` package `package_name` uses.
    ///
    /// # Errors
    ///
    /// Returns a [`Failure`] naming the specific problem: a project that
    /// cannot be located, an absent or wrongly-shaped `tasks` list, an invalid
    /// or duplicated name, a name that would hide `std` or `core`, a name with
    /// no matching dependency, a dependency declared only under a `cfg(...)`
    /// target, a dependency that resolves to a crate whose `task` value is
    /// missing, `false`, or not a boolean, or one built on another `rituals`
    /// than `package_name`'s, or on none.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// use rituals_compose::metadata;
    ///
    /// // Reads a document `fetch` already produced from a real
    /// // `cargo metadata` call, so this example stays `no_run`.
    /// let document = metadata::fetch(Path::new("."))?;
    /// let entries = document.resolve_task_list("demo-ritual")?;
    /// println!("{} tasks imported", entries.len());
    /// # Ok::<(), rituals::Failure>(())
    /// ```
    pub fn resolve_task_list(&self, package_name: &str) -> Result<Vec<Entry>, Failure> {
        crate::task_list::resolve(self, package_name)
    }

    /// Refuses unless the dependency `package_name` declares under `key` is a
    /// task: a normal dependency, present on every target, that resolves to
    /// a crate declaring `[package.metadata.ritual] task = true` and built on
    /// the very `rituals` package `package_name` uses. Two packages called
    /// `rituals` are two crates to Rust, whatever their versions, and the
    /// generated file hands one's `Task` to the other's `run`.
    ///
    /// This is the question an import asks of a dependency somebody else
    /// wrote, once Cargo has declared it and before it joins the task list.
    /// The dependency is found the way [`Metadata::resolve_task_list`] finds
    /// the one a listed name stands for, by the extern-crate name rustc gives
    /// `key` (the key with `-` read as `_`), and judged by the same rule, so
    /// whatever this accepts the resolver accepts once `key` is in the list.
    /// Nothing is read from the dependency's own manifest: what the crate
    /// declares about itself is in this document, whether it came from a
    /// registry, a git repository or a path.
    ///
    /// # Errors
    ///
    /// Returns a [`Failure`] saying what is wrong and what to do about it
    /// when `package_name` cannot be located, when it has no dependency
    /// under `key`, when that dependency is only a dev- or build-dependency
    /// or only present under a `cfg(...)` target, when the crate it
    /// resolves to does not declare `task = true`, when it declares `task` as
    /// something other than a boolean, or when it is built on another
    /// `rituals` than `package_name`'s, or on none.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// use rituals::Name;
    /// use rituals_compose::metadata;
    ///
    /// // Reads a document `fetch` already produced from a real
    /// // `cargo metadata` call, so this example stays `no_run`.
    /// let document = metadata::fetch(Path::new("."))?;
    /// document.ensure_dependency_is_a_task("demo-ritual", &Name::new("hail")?)?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn ensure_dependency_is_a_task(&self, package_name: &str, key: &Name) -> Outcome {
        crate::task_list::ensure_dependency_is_a_task(self, package_name, key)
    }

    /// Like [`Metadata::resolve_task_list`], with every occurrence of `key`
    /// left out of the list before anything is checked.
    ///
    /// What a task that is about to take `key` out needs to know first: that
    /// the list it leaves behind still resolves, so that regenerating after
    /// the removal cannot fail on some other entry. Whatever is wrong with
    /// `key` itself is not looked at, so a broken key can be the one removed.
    /// A `key` that is not in the list changes nothing.
    ///
    /// # Errors
    ///
    /// Returns the [`Failure`] [`Metadata::resolve_task_list`] would, for any
    /// name other than `key`.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// use rituals_compose::metadata;
    ///
    /// // Reads a document `fetch` already produced from a real
    /// // `cargo metadata` call, so this example stays `no_run`.
    /// let document = metadata::fetch(Path::new("."))?;
    /// let remaining = document.resolve_task_list_excluding("demo-ritual", "lint")?;
    /// println!("{} tasks would remain", remaining.len());
    /// # Ok::<(), rituals::Failure>(())
    /// ```
    pub fn resolve_task_list_excluding(
        &self,
        package_name: &str,
        key: &str,
    ) -> Result<Vec<Entry>, Failure> {
        crate::task_list::resolve_excluding(self, package_name, key)
    }

    /// Reads every key in `package_name`'s `[package.metadata.ritual] tasks`
    /// list, in manifest order, and answers what each one imports: its
    /// package, its directory, whether that is a member of the workspace,
    /// and what else depends on it.
    ///
    /// A pure read that checks less than [`Metadata::resolve_task_list`]. A
    /// key need not be a usable name or name a task crate, because a person
    /// taking a broken key out is exactly who needs to see it; a key with no
    /// normal dependency behind it is reported as having no package.
    ///
    /// # Errors
    ///
    /// Returns a [`Failure`] when `package_name` cannot be located, when its
    /// `tasks` list is absent or not a list of strings, and when
    /// `cargo metadata` puts a key's package somewhere other than its
    /// dependency's `path` says.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// use rituals_compose::metadata;
    ///
    /// // Reads a document `fetch` already produced from a real
    /// // `cargo metadata` call, so this example stays `no_run`.
    /// let document = metadata::fetch(Path::new("."))?;
    /// for task in document.task_imports("demo-ritual")? {
    ///     println!("{} imports {:?}", task.key(), task.package_name());
    /// }
    /// # Ok::<(), rituals::Failure>(())
    /// ```
    pub fn task_imports(&self, package_name: &str) -> Result<Vec<TaskImport<'_>>, Failure> {
        crate::task_imports::read(self, package_name)
    }

    /// Names every package this document did not load that declares a path
    /// dependency under `directory` that Cargo reads, of any kind, target or
    /// optional status. A `[patch]` or `[replace]` in a manifest other than
    /// the workspace's root is not one: Cargo ignores it.
    ///
    /// Completes [`TaskImport::other_dependents`], which reads only the
    /// packages this document holds. Cargo reads the manifest of every
    /// declared path dependency when it resolves the lockfile, whatever the
    /// features, but `cargo metadata` lists only the packages the active
    /// features reach: a crate outside the workspace behind an optional
    /// dependency no feature turns on is read, and is not here. So each such
    /// crate's own manifest is read, and so are those of the path crates it
    /// declares in turn, the walk [`Metadata::manifests_cargo_reads`] makes,
    /// until there are none left that nothing has asked about. A path crate
    /// whose directory holds no manifest is left out. Packages under
    /// `directory` are not asked about: they go with it.
    ///
    /// # Errors
    ///
    /// Returns a [`Failure`] naming the manifest when one of those crates'
    /// manifests exists but cannot be read or does not parse as TOML, so a caller
    /// deleting `directory` cannot tell whether something would still read
    /// it.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// use rituals_compose::metadata;
    ///
    /// // Runs `cargo metadata` against a workspace on disk, so this example
    /// // is `no_run`.
    /// let document = metadata::fetch(Path::new("."))?;
    /// let dependents = document.dependents_outside_the_graph(Path::new(".rituals/lint"))?;
    /// if !dependents.is_empty() {
    ///     println!("still read by {}", dependents.join(", "));
    /// }
    /// # Ok::<(), rituals::Failure>(())
    /// ```
    pub fn dependents_outside_the_graph(&self, directory: &Path) -> Result<Vec<String>, Failure> {
        crate::task_imports::dependents_outside_the_graph(self, directory)
    }

    /// Returns the directory of every workspace member, each holding its
    /// manifest.
    ///
    /// A build can start in any of them, and Cargo reads the configuration
    /// files of the directory a build starts in, so a check of what that
    /// configuration points at starts from each.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// use rituals_compose::metadata;
    ///
    /// // Reads a document `fetch` already produced from a real
    /// // `cargo metadata` call, so this example stays `no_run`.
    /// let document = metadata::fetch(Path::new("."))?;
    /// for directory in document.member_directories() {
    ///     println!("a build may start in {}", directory.display());
    /// }
    /// # Ok::<(), rituals::Failure>(())
    /// ```
    #[must_use]
    pub fn member_directories(&self) -> Vec<&Path> {
        self.packages
            .iter()
            .filter(|package| self.workspace_members.contains(&package.id))
            .filter_map(|package| package.manifest_path.parent())
            .collect()
    }

    /// Reports whether a workspace member's manifest is in `directory`, by
    /// Cargo's own count of members: an entry in `[workspace] members`, a
    /// glob that matches it, and a path dependency of another member inside
    /// the workspace root each make one.
    ///
    /// Both paths are compared once `.` and `..` are resolved as text, the
    /// way Cargo spells every path it reports.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// use rituals_compose::metadata;
    ///
    /// // Reads a document `fetch` already produced from a real
    /// // `cargo metadata` call, so this example stays `no_run`.
    /// let document = metadata::fetch(Path::new("."))?;
    /// if !document.has_member_in(Path::new("/project/lints/greet")) {
    ///     println!("lints/greet builds only once something makes it a member");
    /// }
    /// # Ok::<(), rituals::Failure>(())
    /// ```
    #[must_use]
    pub fn has_member_in(&self, directory: &Path) -> bool {
        let directory = crate::paths::normalize(directory);
        self.member_directories()
            .into_iter()
            .any(|member| crate::paths::normalize(member) == directory)
    }

    /// Returns every member of this workspace, each as a package a task can
    /// ask about, in the order the document lists its packages.
    ///
    /// A dependency pulled in from outside the workspace is not a member,
    /// however it is reached.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// use rituals_compose::metadata;
    ///
    /// // Reads a document `fetch` already produced from a real
    /// // `cargo metadata` call, so this example stays `no_run`.
    /// let document = metadata::fetch(Path::new("."))?;
    /// for member in document.workspace_members() {
    ///     if member.declares_a_task_crate() {
    ///         println!("{} is a task", member.package_name());
    ///     }
    /// }
    /// # Ok::<(), rituals::Failure>(())
    /// ```
    #[must_use]
    pub fn workspace_members(&self) -> Vec<WorkspaceMember<'_>> {
        self.packages
            .iter()
            .filter(|package| self.workspace_members.contains(&package.id))
            .map(|package| WorkspaceMember { package })
            .collect()
    }

    /// Reports whether any workspace member in this document is already
    /// named `name` — a task's crate is named after the command, so this is
    /// what tells `create` a name is already taken by an unrelated package.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// use rituals::Name;
    /// use rituals_compose::metadata;
    ///
    /// // Reads a document `fetch` already produced from a real
    /// // `cargo metadata` call, so this example stays `no_run`.
    /// let document = metadata::fetch(Path::new("."))?;
    /// let name = Name::new("lint")?;
    /// if document.has_workspace_member(&name) {
    ///     println!("`lint` already names a workspace package");
    /// }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn has_workspace_member(&self, name: &Name) -> bool {
        self.has_member_package(name.as_str())
    }

    /// Refuses when no member of this workspace is a package called
    /// `package_name`.
    ///
    /// A command line is identified with its project by package name, and
    /// nothing more. That catches the global binary's `create` run inside a
    /// project, and a project's own command line run inside another project
    /// whose CLI crate has a different package name.
    ///
    /// Two projects whose CLI crates share a package name pass this check:
    /// one project's built binary, run by hand inside the other, is taken
    /// for that project's own. The writes land in the current workspace, but
    /// the collision check before writing reads the running binary's top
    /// level, which is the other project's. So the check can be wrong both
    /// ways:
    ///
    /// - A false accept: a name that collides with one of the current
    ///   project's own top-level commands is written. The project's command
    ///   line then refuses to start, naming both commands, and because
    ///   `regenerate` is unreachable until it starts, the fix is a hand edit:
    ///   drop the entry from `[package.metadata.ritual] tasks` and its mount
    ///   line from the generated file.
    /// - A false refusal: a name that is free in the current project is
    ///   refused because it collides in the other.
    ///
    /// Both are accepted. Only a built binary run by hand, inside a
    /// different project whose CLI crate has the same package name, can
    /// reach them; nothing in ordinary use through a project's own alias
    /// does. Both fail loudly and say what to change. It is the same kind of
    /// case as the bundle mounted by hand under the bin's name, which no
    /// check before writing can see either and which surfaces at the next
    /// startup.
    ///
    /// `command` and `arguments` are what the person typed after the
    /// binary's name, such as `create` and `lint`; the refusal hands them back
    /// as the command to run in their own project. `arguments` is empty for
    /// a command that takes none.
    ///
    /// # Errors
    ///
    /// Returns a [`Failure`] that names the command to run instead when no
    /// workspace member is called `package_name`.
    pub(crate) fn ensure_runs_in_its_own_project(
        &self,
        package_name: &str,
        command: &str,
        arguments: &str,
    ) -> Result<(), Failure> {
        if self.has_member_package(package_name) {
            return Ok(());
        }
        Err(outside_its_project_refusal(command, arguments))
    }

    /// Whether any workspace member in this document is called
    /// `package_name`.
    fn has_member_package(&self, package_name: &str) -> bool {
        self.packages.iter().any(|candidate| {
            self.workspace_members.contains(&candidate.id) && candidate.name == package_name
        })
    }

    /// The lines every file ritual writes in this workspace opens with: the
    /// workspace manifest's `[workspace.metadata.ritual] header`, or
    /// [`Header::none`] when it names none.
    ///
    /// # Errors
    ///
    /// Returns a [`Failure`] naming the workspace manifest when `header` is
    /// not one string, or quoting what [`Header::new`] refuses in it.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// use rituals_compose::metadata;
    ///
    /// // `header` reads a document `fetch` already produced from a real
    /// // `cargo metadata` call, so this example stays `no_run`.
    /// let document = metadata::fetch(Path::new("."))?;
    /// let header = document.header()?;
    /// println!("{} lines open every file ritual writes", header.lines().len());
    /// # Ok::<(), rituals::Failure>(())
    /// ```
    pub fn header(&self) -> Result<Header, Failure> {
        header::read(&self.tools, &self.workspace_root.join("Cargo.toml"))
    }
}

/// The refusal for a command line run outside the project it belongs to.
///
/// The running binary cannot see what the project the person stands in
/// calls its own command line, so the remedy names the default, `ritual`,
/// and the shape a `--cli` project uses. `command` and `arguments` are what
/// the person typed after the binary's name, such as `import` and
/// `greeter`, and `arguments` is empty for a command that takes none.
///
/// # Examples
///
/// ```
/// use rituals_compose::metadata;
///
/// assert_eq!(
///     metadata::outside_its_project_refusal("import", "greeter").to_string(),
///     "`import` works inside the project this command line belongs to; in your project, \
///      run `cargo ritual import greeter` (or `cargo <name> ritual import greeter` if it was \
///      made with `--cli <name>`)"
/// );
/// ```
#[must_use]
pub fn outside_its_project_refusal(command: &str, arguments: &str) -> Failure {
    let typed = if arguments.is_empty() {
        command.to_string()
    } else {
        format!("{command} {arguments}")
    };
    Failure::new(format!(
        "`{command}` works inside the project this command line belongs to; in your project, \
         run `cargo ritual {typed}` (or `cargo <name> ritual {typed}` if it was made with \
         `--cli <name>`)"
    ))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rituals::{Failure, Name};

    use super::{
        Metadata, WorkspaceMember, ensure_inside_a_project, fetch_in_its_own_project,
        outside_its_project_refusal, parse,
    };
    use crate::rollback::{Wording, attempt};
    use crate::test_support::{ScratchDir, TestOutcome};

    #[test]
    fn the_outside_project_refusal_hands_back_the_command_to_run() {
        assert_eq!(
            outside_its_project_refusal("create", "lint").to_string(),
            "`create` works inside the project this command line belongs to; in your project, run \
             `cargo ritual create lint` (or `cargo <name> ritual create lint` if it was made with \
             `--cli <name>`)"
        );
        assert_eq!(
            outside_its_project_refusal("regenerate", "").to_string(),
            "`regenerate` works inside the project this command line belongs to; in your \
             project, run `cargo ritual regenerate` (or `cargo <name> ritual regenerate` if it \
             was made with `--cli <name>`)"
        );
    }

    /// A workspace with one package, `demo`, that has no dependencies, so
    /// `cargo metadata` runs against it with nothing to fetch.
    fn scratch_package(tag: &str) -> Result<ScratchDir, Box<dyn std::error::Error>> {
        let scratch = ScratchDir::new(tag)?;
        std::fs::create_dir_all(scratch.path().join("src"))?;
        std::fs::write(
            scratch.path().join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )?;
        std::fs::write(scratch.path().join("src/lib.rs"), "")?;
        Ok(scratch)
    }

    /// What the rollback appends to a failure of a run that put something
    /// back, such as the lockfile `cargo metadata` wrote before it refused.
    const PUT_BACK: &str = "; ritual put the project back as it found it";

    /// [`fetch_in_its_own_project`] as a task calls it: inside a run that
    /// records what `cargo metadata` writes. The failure is returned as the
    /// run reports it: with the rollback's words when it put something back,
    /// and bare when it had nothing to put back.
    fn fetch_in_a_run(directory: &Path, package: &str) -> Result<Metadata, Failure> {
        attempt(
            Wording::project(directory, "running `cargo ritual import greeter` again"),
            |changes| fetch_in_its_own_project(changes, directory, package, "import", "greeter"),
        )
    }

    /// `message` without the rollback's report, which is asserted to be
    /// there: for a refusal that came after `cargo metadata` wrote a lockfile
    /// the rollback removed.
    fn without_the_put_back_report(message: &str) -> &str {
        message.strip_suffix(PUT_BACK).unwrap_or_else(|| {
            unreachable!("the rollback removed the lockfile and says so: {message}")
        })
    }

    /// Asked before any run begins, so the refusal is the whole message: it
    /// does not say a project was put back where there is none.
    #[test]
    fn outside_any_workspace_the_refusal_says_to_work_inside_a_project() -> TestOutcome {
        // Cargo's own words here are "could not find `Cargo.toml`", which
        // says nothing about what to do; the person is told the command to
        // run inside their project instead.
        let scratch = ScratchDir::new("fetch-outside-any-workspace")?;

        let outcome = ensure_inside_a_project(scratch.path(), "import", "greeter");

        assert_eq!(
            outcome.err().map(|failure| failure.to_string()),
            Some(outside_its_project_refusal("import", "greeter").to_string()),
            "expected a directory with no project to be refused, with nothing after the \
             refusal"
        );
        Ok(())
    }

    #[test]
    fn inside_a_project_the_check_passes_and_writes_nothing() -> TestOutcome {
        let scratch = scratch_package("ensure-inside-a-project")?;

        ensure_inside_a_project(scratch.path(), "import", "greeter")?;

        assert!(
            !scratch.path().join("Cargo.lock").exists(),
            "asking whether there is a project writes no lockfile"
        );
        Ok(())
    }

    /// `cargo locate-project` is the authority on whether a manifest is
    /// found at or above a directory: a package the test writes is inside, a
    /// directory below the package is inside too, and a directory it leaves
    /// empty is outside.
    #[test]
    fn a_scratch_package_is_inside_a_project_and_an_empty_directory_is_not() -> TestOutcome {
        let package = scratch_package("inside-a-package")?;
        let empty = ScratchDir::new("inside-nothing")?;

        ensure_inside_a_project(package.path(), "import", "greeter")?;
        ensure_inside_a_project(&package.path().join("src"), "import", "greeter")?;
        assert_eq!(
            ensure_inside_a_project(empty.path(), "import", "greeter")
                .err()
                .map(|failure| failure.to_string()),
            Some(outside_its_project_refusal("import", "greeter").to_string())
        );
        Ok(())
    }

    #[test]
    fn inside_another_projects_workspace_the_refusal_is_the_same() -> TestOutcome {
        let scratch = scratch_package("fetch-another-workspace")?;

        let outcome = fetch_in_a_run(scratch.path(), "demo-ritual");

        let message = outcome
            .err()
            .ok_or("expected a workspace without the package to be refused")?
            .to_string();
        assert_eq!(
            without_the_put_back_report(&message),
            outside_its_project_refusal("import", "greeter").to_string(),
            "expected a workspace without the package to be refused"
        );
        assert!(
            !scratch.path().join("Cargo.lock").exists(),
            "a refused fetch leaves no lockfile behind"
        );
        Ok(())
    }

    #[test]
    fn inside_the_workspace_the_package_belongs_to_the_document_is_returned() -> TestOutcome {
        let scratch = scratch_package("fetch-own-workspace")?;

        let document = fetch_in_a_run(scratch.path(), "demo")?;

        assert!(document.has_workspace_member(&valid_name("demo")));
        Ok(())
    }

    /// A manifest under a workspace root that does not list it has a
    /// project, but one Cargo cannot read. Cargo's own refusal says what is
    /// wrong with it, which "work inside a project" would hide.
    #[test]
    fn a_workspace_cargo_cannot_read_keeps_cargos_own_refusal() -> TestOutcome {
        let scratch = ScratchDir::new("fetch-unreadable-workspace")?;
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

        let outcome = fetch_in_a_run(&member, "not-listed");

        let message = outcome
            .err()
            .ok_or("expected cargo to refuse this directory")?
            .to_string();
        assert!(
            message.starts_with("cargo locate-project failed: "),
            "expected cargo's own refusal; got: {message}"
        );
        assert!(
            !message.ends_with(PUT_BACK),
            "cargo refused before writing anything, so there was nothing to put back; got: \
             {message}"
        );
        assert!(
            !scratch.path().join("Cargo.lock").exists(),
            "a workspace cargo cannot read is refused without asking it for metadata, which \
             would write a lockfile"
        );
        Ok(())
    }

    /// Runs `fetch_in_its_own_project` in `directory`, which is the project
    /// of package `demo`, inside a run that then ends as `ending`, and returns
    /// what the run reported.
    fn fetch_then(directory: &Path, ending: Result<(), Failure>) -> Result<(), Failure> {
        attempt(
            Wording::project(directory, "running `cargo ritual import greeter` again"),
            |changes| {
                fetch_in_its_own_project(changes, directory, "demo", "import", "greeter")?;
                ending
            },
        )
    }

    /// `cargo metadata` creates the lockfile a project lacks, so a run that
    /// fetches and is then refused has to take it back out. The control is
    /// the same fetch in a run that succeeds, which keeps the lockfile and so
    /// proves that cargo wrote it.
    #[test]
    fn a_lockfile_cargo_creates_is_removed_when_the_run_fails() -> TestOutcome {
        let scratch = scratch_package("fetch-creates-lockfile")?;
        let lockfile = scratch.path().join("Cargo.lock");

        fetch_then(scratch.path(), Ok(()))?;
        assert!(
            lockfile.exists(),
            "cargo metadata is expected to write a lockfile here; if it did not, this test \
             proves nothing about removing one"
        );
        std::fs::remove_file(&lockfile)?;

        let outcome = fetch_then(scratch.path(), Err(Failure::new("refused")));

        assert!(outcome.is_err(), "expected the run to fail");
        assert!(!lockfile.exists(), "the lockfile the run made must be gone");
        Ok(())
    }

    /// A lockfile that no longer matches the manifest is rewritten by `cargo
    /// metadata`, so the run puts its old bytes back when it fails.
    #[test]
    fn a_stale_lockfile_cargo_rewrites_is_restored_when_the_run_fails() -> TestOutcome {
        let scratch = scratch_package("fetch-rewrites-lockfile")?;
        let lockfile = scratch.path().join("Cargo.lock");
        let generated = crate::cargo::command()
            .arg("generate-lockfile")
            .current_dir(scratch.path())
            .output()?;
        assert!(generated.status.success(), "cargo made a lockfile");
        // A dependency the lockfile does not know about makes it stale.
        let helper = scratch.path().join("helper");
        std::fs::create_dir_all(helper.join("src"))?;
        std::fs::write(
            helper.join("Cargo.toml"),
            "[package]\nname = \"helper\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )?;
        std::fs::write(helper.join("src/lib.rs"), "")?;
        std::fs::write(
            scratch.path().join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [dependencies]\nhelper = { path = \"helper\" }\n",
        )?;
        let stale = std::fs::read(&lockfile)?;

        fetch_then(scratch.path(), Ok(()))?;
        assert_ne!(
            std::fs::read(&lockfile)?,
            stale,
            "cargo metadata is expected to rewrite a stale lockfile; if it did not, this test \
             proves nothing about restoring one"
        );
        std::fs::write(&lockfile, &stale)?;

        let outcome = fetch_then(scratch.path(), Err(Failure::new("refused")));

        assert!(outcome.is_err(), "expected the run to fail");
        assert_eq!(
            std::fs::read(&lockfile)?,
            stale,
            "the old bytes must be back"
        );
        Ok(())
    }

    fn assert_send<T: Send>() {}
    fn assert_sync<T: Sync>() {}

    #[test]
    fn metadata_is_send_and_sync() {
        assert_send::<Metadata>();
        assert_sync::<Metadata>();
    }

    /// A `Name` from a literal already known to be valid.
    fn valid_name(value: &str) -> Name {
        Name::new(value).expect("a test passes only names it knows are valid")
    }

    /// A `cargo metadata --format-version 1` document captured from a
    /// scratch workspace built to exercise every shape this module and
    /// `project.rs` read: a composed CLI with `[package.metadata.ritual]
    /// tasks = [...]`, a task crate with no metadata table at all, one with
    /// `task = true`, one reached through a Cargo dependency rename, one
    /// reached through a dependency key that is a Rust keyword (`move`),
    /// one that is a dev-dependency only, and one with a malformed
    /// `[package.metadata.ritual]` table (`task = "true"`, a string). The
    /// capturing machine's absolute paths are replaced with
    /// `/scrubbed/checkout` throughout.
    const DEMO_WORKSPACE: &str = include_str!("fixtures/demo-workspace.json");

    #[test]
    fn parses_the_document_version() {
        let metadata = parse(DEMO_WORKSPACE.as_bytes());
        assert!(
            metadata.is_ok(),
            "expected the fixture to parse: {metadata:?}"
        );
        if let Ok(metadata) = metadata {
            assert_eq!(metadata.version, 1);
        }
    }

    #[test]
    fn a_future_format_version_is_refused() {
        let future_version = DEMO_WORKSPACE.replacen("\"version\": 1,", "\"version\": 2,", 1);
        let metadata = parse(future_version.as_bytes());
        assert!(
            metadata.is_err(),
            "expected an unsupported version to be refused"
        );
        if let Err(error) = metadata {
            assert!(error.to_string().contains('2'));
        }
    }

    /// Every package in the fixture is a member; one taken out of
    /// `workspace_members` stands for a dependency outside the workspace.
    #[test]
    fn member_directories_are_each_members_manifest_directory_and_no_other() -> TestOutcome {
        let directories_of = |document: &str| -> Result<Vec<String>, rituals::Failure> {
            Ok(parse(document.as_bytes())?
                .member_directories()
                .iter()
                .map(|directory| directory.display().to_string())
                .collect())
        };
        let member = |name: &str| format!("/scrubbed/checkout/{name}");

        assert_eq!(
            directories_of(DEMO_WORKSPACE)?,
            [
                "cli",
                "task-dev-only",
                "task-keyword",
                "task-malformed",
                "task-null",
                "task-renamed-source",
                "task-true",
            ]
            .map(member)
        );

        let task_true_outside = DEMO_WORKSPACE.replacen(
            "task-null#0.1.0\",\n    \"path+file:///scrubbed/checkout/task-true#0.1.0\",",
            "task-null#0.1.0\",",
            1,
        );
        assert_ne!(task_true_outside, DEMO_WORKSPACE);
        assert!(!directories_of(&task_true_outside)?.contains(&member("task-true")));
        Ok(())
    }

    /// A member's directory is found however `.` and `..` spell it; a
    /// directory that only shares a name prefix with a member, the
    /// workspace's root, and a member the document no longer counts are
    /// not members.
    #[test]
    fn has_member_in_answers_for_a_members_directory_and_no_other() -> TestOutcome {
        let document = parse(DEMO_WORKSPACE.as_bytes())?;
        assert!(document.has_member_in(Path::new("/scrubbed/checkout/task-true")));
        assert!(document.has_member_in(Path::new("/scrubbed/checkout/./cli/../task-true")));
        assert!(!document.has_member_in(Path::new("/scrubbed/checkout/task")));
        assert!(!document.has_member_in(Path::new("/scrubbed/checkout")));
        assert!(!document.has_member_in(Path::new("/scrubbed/checkout/task-true/src")));

        let task_true_outside = DEMO_WORKSPACE.replacen(
            "task-null#0.1.0\",\n    \"path+file:///scrubbed/checkout/task-true#0.1.0\",",
            "task-null#0.1.0\",",
            1,
        );
        assert_ne!(task_true_outside, DEMO_WORKSPACE);
        assert!(
            !parse(task_true_outside.as_bytes())?
                .has_member_in(Path::new("/scrubbed/checkout/task-true"))
        );
        Ok(())
    }

    #[test]
    fn a_package_with_no_metadata_table_reports_null() -> TestOutcome {
        let metadata = parse(DEMO_WORKSPACE.as_bytes())?;

        let package = metadata
            .packages
            .iter()
            .find(|package| package.name == "task-null");
        assert!(
            package.is_some(),
            "expected a task-null package in the fixture"
        );
        if let Some(package) = package {
            assert!(package.metadata.is_null());
        }
        Ok(())
    }

    #[test]
    fn a_package_with_task_true_reports_it() -> TestOutcome {
        let metadata = parse(DEMO_WORKSPACE.as_bytes())?;

        let package = metadata
            .packages
            .iter()
            .find(|package| package.name == "task-true");
        assert!(
            package.is_some(),
            "expected a task-true package in the fixture"
        );
        if let Some(package) = package {
            assert_eq!(package.metadata["ritual"]["task"], serde_json::json!(true));
        }
        Ok(())
    }

    #[test]
    fn a_malformed_ritual_table_is_still_captured_as_a_raw_value() -> TestOutcome {
        let metadata = parse(DEMO_WORKSPACE.as_bytes())?;

        let package = metadata
            .packages
            .iter()
            .find(|package| package.name == "task-malformed");
        assert!(
            package.is_some(),
            "expected a task-malformed package in the fixture"
        );
        if let Some(package) = package {
            // A string, not the boolean the framework requires — parsing
            // must not fail on this; the semantic check belongs to the
            // resolver that reads this value, not to this module.
            assert_eq!(
                package.metadata["ritual"]["task"],
                serde_json::json!("true")
            );
        }
        Ok(())
    }

    #[test]
    fn the_composed_cli_packages_tasks_list_is_read() -> TestOutcome {
        let metadata = parse(DEMO_WORKSPACE.as_bytes())?;

        let cli = metadata
            .packages
            .iter()
            .find(|package| package.name == "demo-ritual");
        assert!(
            cli.is_some(),
            "expected a demo-ritual package in the fixture"
        );
        if let Some(cli) = cli {
            assert_eq!(
                cli.metadata["ritual"]["tasks"],
                serde_json::json!(["task-true", "renamed", "move"])
            );
        }
        Ok(())
    }

    #[test]
    fn a_renamed_dependency_carries_its_rename() -> TestOutcome {
        let metadata = parse(DEMO_WORKSPACE.as_bytes())?;

        let cli = metadata
            .packages
            .iter()
            .find(|package| package.name == "demo-ritual");
        assert!(
            cli.is_some(),
            "expected a demo-ritual package in the fixture"
        );
        if let Some(cli) = cli {
            let renamed = cli
                .dependencies
                .iter()
                .find(|dependency| dependency.name == "task-renamed-source");
            assert!(
                renamed.is_some(),
                "expected the renamed dependency in the fixture"
            );
            if let Some(renamed) = renamed {
                assert_eq!(renamed.rename.as_deref(), Some("renamed"));
            }
        }
        Ok(())
    }

    #[test]
    fn a_keyword_dependency_key_is_reported_without_a_raw_prefix() -> TestOutcome {
        let metadata = parse(DEMO_WORKSPACE.as_bytes())?;

        let node = metadata
            .resolve
            .nodes
            .iter()
            .find(|node| node.id.contains("demo-ritual"));
        assert!(
            node.is_some(),
            "expected the composed CLI's resolve node in the fixture"
        );
        if let Some(node) = node {
            let keyword_dependency = node
                .deps
                .iter()
                .find(|dependency| dependency.name == "move");
            assert!(
                keyword_dependency.is_some(),
                "expected the `move` extern-crate name in the resolved graph"
            );
        }
        Ok(())
    }

    #[test]
    fn a_dev_dependency_is_reported_with_a_dev_kind() -> TestOutcome {
        let metadata = parse(DEMO_WORKSPACE.as_bytes())?;

        let cli = metadata
            .packages
            .iter()
            .find(|package| package.name == "demo-ritual");
        assert!(
            cli.is_some(),
            "expected a demo-ritual package in the fixture"
        );
        if let Some(cli) = cli {
            let dev_dependency = cli
                .dependencies
                .iter()
                .find(|dependency| dependency.name == "task-dev-only");
            assert!(
                dev_dependency.is_some(),
                "expected the dev dependency in the fixture"
            );
            if let Some(dev_dependency) = dev_dependency {
                assert_eq!(dev_dependency.kind.as_deref(), Some("dev"));
            }
        }
        Ok(())
    }

    #[test]
    fn has_workspace_member_finds_a_real_member_and_not_an_unrelated_name() {
        let metadata = parse(DEMO_WORKSPACE.as_bytes());
        assert!(
            metadata.is_ok(),
            "expected the fixture to parse: {metadata:?}"
        );
        if let Ok(metadata) = metadata {
            assert!(metadata.has_workspace_member(&valid_name("demo-ritual")));
            assert!(metadata.has_workspace_member(&valid_name("task-true")));
            assert!(!metadata.has_workspace_member(&valid_name("no-such-package")));
        }
    }

    /// Every package in the fixture is a member, in the order the document
    /// lists the packages; one taken out of `workspace_members` stands for a
    /// dependency outside the workspace.
    #[test]
    fn workspace_members_are_the_member_packages_and_no_other() -> TestOutcome {
        let metadata = parse(DEMO_WORKSPACE.as_bytes())?;

        let members: Vec<(&str, String, String)> = metadata
            .workspace_members()
            .iter()
            .map(|member| {
                (
                    member.package_name(),
                    member.manifest_path().display().to_string(),
                    member.directory().display().to_string(),
                )
            })
            .collect();

        assert_eq!(
            members,
            [
                "demo-ritual:cli",
                "task-dev-only:task-dev-only",
                "task-keyword:task-keyword",
                "task-malformed:task-malformed",
                "task-null:task-null",
                "task-renamed-source:task-renamed-source",
                "task-true:task-true",
            ]
            .map(|pair| {
                let (name, directory) = pair.split_once(':').unwrap_or((pair, pair));
                (
                    name,
                    format!("/scrubbed/checkout/{directory}/Cargo.toml"),
                    format!("/scrubbed/checkout/{directory}"),
                )
            })
        );

        let task_true_outside = DEMO_WORKSPACE.replacen(
            "task-null#0.1.0\",\n    \"path+file:///scrubbed/checkout/task-true#0.1.0\",",
            "task-null#0.1.0\",",
            1,
        );
        assert_ne!(task_true_outside, DEMO_WORKSPACE);
        let without = parse(task_true_outside.as_bytes())?;
        assert!(
            without
                .workspace_members()
                .iter()
                .all(|member| member.package_name() != "task-true"),
            "a package outside the workspace is not one of its members"
        );
        Ok(())
    }

    /// Only `task = true` makes a crate a task: a missing table, a missing
    /// key and a key that is not a boolean all say no, by the one rule the
    /// task list is resolved with.
    #[test]
    fn a_member_declares_a_task_crate_only_with_task_true() -> TestOutcome {
        let metadata = parse(DEMO_WORKSPACE.as_bytes())?;

        let tasks: Vec<&str> = metadata
            .workspace_members()
            .iter()
            .filter(|member| member.declares_a_task_crate())
            .map(WorkspaceMember::package_name)
            .collect();

        // `demo-ritual` declares `tasks`, not `task`; `task-malformed` has
        // `task = "true"`, a string; `task-null` has no metadata at all.
        assert_eq!(tasks, ["task-keyword", "task-renamed-source", "task-true"]);
        Ok(())
    }

    /// Path packages, whether or not members: `rituals` is in the fixture's
    /// graph but not one of its members.
    #[test]
    fn path_package_manifests_include_members_and_path_crates_that_are_not() -> TestOutcome {
        let metadata = parse(DEMO_WORKSPACE.as_bytes())?;
        let displayed = |manifests: Vec<&Path>| -> Vec<String> {
            manifests
                .iter()
                .map(|manifest| manifest.display().to_string())
                .collect()
        };

        assert_eq!(
            displayed(metadata.path_package_manifests()),
            [
                "cli",
                "rituals",
                "task-dev-only",
                "task-keyword",
                "task-malformed",
                "task-null",
                "task-renamed-source",
                "task-true",
            ]
            .map(|directory| format!("/scrubbed/checkout/{directory}/Cargo.toml"))
        );
        Ok(())
    }

    /// A package from a registry or a git source is not the project's own,
    /// whatever directory its sources were unpacked into.
    #[test]
    fn a_package_with_a_source_is_not_a_path_package() -> TestOutcome {
        let from_a_registry = DEMO_WORKSPACE.replacen(
            concat!(
                "\"id\": \"path+file:///scrubbed/checkout/rituals#0.1.2\",\n",
                "      \"license\": null,\n",
                "      \"license_file\": null,\n",
                "      \"description\": null,\n",
                "      \"source\": null,",
            ),
            concat!(
                "\"id\": \"path+file:///scrubbed/checkout/rituals#0.1.2\",\n",
                "      \"license\": null,\n",
                "      \"license_file\": null,\n",
                "      \"description\": null,\n",
                "      \"source\": \"registry+https://github.com/rust-lang/crates.io-index\",",
            ),
            1,
        );
        assert_ne!(from_a_registry, DEMO_WORKSPACE);
        let metadata = parse(from_a_registry.as_bytes())?;

        let manifests = metadata.path_package_manifests();

        assert!(
            !manifests.contains(&Path::new("/scrubbed/checkout/rituals/Cargo.toml")),
            "a package with a source is not a path package: {manifests:?}"
        );
        assert_eq!(manifests.len(), 7);
        Ok(())
    }
}
