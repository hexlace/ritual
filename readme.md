# Ritual

[![CI](https://github.com/hexlace/ritual/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/hexlace/ritual/actions/workflows/ci.yml)

**Give every project its own CLI, built from tasks that are just crates.**

Every project grows commands. Build this, seed that, check the other thing. A
real CLI is the right home for them, and almost nobody writes one, because
wiring up clap for your own repo is a chore that only happens once the pain
gets bad enough.

Ritual makes it the starting point. `ritual new` gives a project its CLI, and
every task you create shows up in it.

Tasks are crates, so they travel like crates. Group them into a **bundle**
(also a crate) and a whole team shares one toolkit: add one dependency, and
every project gets every task, namespaced, updated through `cargo update` with
no extra thought. Need just one task from someone else? Import that one alone.

There's no plugin system to learn and no registry but the one you already use.
Importing a ritual *is* a Cargo dependency. It's just Cargo.

## Install

```sh
cargo install --locked rituals-cli
```

The package is `rituals-cli`, plural, and it installs one binary, `ritual`.
The `ritual` and `ritual-cli` crates on crates.io are unrelated projects. You
need the binary only to start a project or a standalone task crate. Inside a
project, everything runs through Cargo.

## Quickstart

```sh
ritual new demo
cd demo
cargo ritual create hello
cargo ritual hello
```

```text
hello has nothing to do yet
```

The first `cargo ritual` builds the project's command line, so Cargo prints
its progress before the output. Later runs reuse the build.

`new` made a Cargo workspace, and `create` put a task in it:

```text
demo/
├── Cargo.toml            the workspace
├── .gitignore
├── .cargo/config.toml    the alias that makes cargo ritual run the command line
├── ritual/               the CLI crate (package demo-ritual)
│   ├── Cargo.toml        says which of its dependencies are tasks
│   └── src/main.rs       generated from that list, never edited by hand
└── .rituals/hello/       the task create scaffolded
    ├── Cargo.toml
    └── src/lib.rs
```

Now give `hello` something to do. Replace `.rituals/hello/src/lib.rs` with:

```rust
use rituals::{Outcome, Task, clap, report};

/// What this task accepts on the command line.
#[derive(clap::Args)]
struct Arguments {
    /// who to greet
    who: String,
}

fn run(arguments: Arguments) -> Outcome {
    report(format!("hello, {}", arguments.who));
    Ok(())
}

#[must_use]
pub fn task() -> Task {
    Task::new("say hello to somebody", run)
}
```

```sh
cargo ritual hello world
```

```text
hello, world
```

`cargo ritual --help` lists `hello` beside ritual's own commands. `new`
makes a project, so it will not run inside one; `create` works inside a project
and outside one. Every command line carries all of ritual's commands, so it looks
the same wherever it runs.

## Concepts

### Terms

- **task**: a crate that marks itself as a task and exposes `task()`.
- **bundle**: a task made of named child tasks.
- **CLI crate**: the crate in your project that imports tasks. `new` puts it
  in `ritual/`.
- **import**: a dependency of the CLI crate that its manifest lists as a task.
- **command line**: what `cargo ritual` runs, built from the CLI crate.
- **generated file**: the CLI crate's `src/main.rs`, written from its
  imports.

### A task is a crate

A crate declares itself a task in its own manifest:

```toml
[package.metadata.ritual]
task = true
```

and exposes one function, `task()`, like the `hello` above. Its arguments
are ordinary clap, re-exported by `rituals`. The first argument to
`Task::new` is the one-line description `--help` shows, not the task's
name: a task never names itself. The
[`rituals` documentation](https://docs.rs/rituals) covers writing one,
including refusing with a `Failure`.

### Importing a task is a dependency

The CLI crate says which of its dependencies are tasks, by dependency key:

```toml
[dependencies]
lint = { path = "../.rituals/lint" }

[package.metadata.ritual]
tasks = ["lint"]
```

`cargo ritual import` writes both halves, the dependency and its entry in
`tasks`, and regenerates the command line, so neither is edited by hand.

The dependency key is the command name. Importing a crate under another name
is the key you give `import`, and it writes one line of plain Cargo:

```toml
check = { package = "acme-linting", git = "https://github.com/acme/rituals" }
```

Path, git and registry sources all work, because they are Cargo's. Moving a
task from one project into a shared repository changes the source field and
nothing else.

### The generated file

`cargo ritual regenerate` writes the CLI crate's `src/main.rs` from the
`tasks` list: one line per import. The file is checked in, so a fresh clone
runs `cargo ritual` with nothing installed but Cargo. It is never edited by
hand.

The file forbids `unsafe` code, since it holds none, so a project that checks
every crate root for `#![forbid(unsafe_code)]` finds it there too.

### A header for every file ritual writes

A project whose source files must all open the same way, such as with a
license notice, names those lines once in its workspace manifest, as one
string, so the notice it already has can be pasted in as it is:

```toml
[workspace.metadata.ritual]
header = """
SPDX-License-Identifier: MIT

Copyright the demo authors.
"""
```

The header's lines are the string's lines, without a comment marker. TOML
drops the line break straight after the opening `"""`, and the one before the
closing `"""` ends the last line, so this header is three lines, the middle one
blank. Every Rust file ritual writes in the project opens with them as `//`
comments, a blank line, empty or only whitespace, as `//` alone, then a
blank line: the generated `src/main.rs`, each time `create`, `import`,
`remove` or `regenerate` writes it, and a task's `src/lib.rs` when `create`
scaffolds it there. A crate `ritual create` makes outside any project has no
workspace to take a header from, and gets none.

A `"""` string reads a backslash as the start of an escape, so write a notice
that holds one as a literal string, between `'''` and `'''`, which takes every
character as it stands.

Before anything is written, ritual refuses a header it can't write, quoting
what is wrong and naming the manifest:

- a line holding a line break other than the line feed that ends it: U+000B
  (vertical tab), U+000C (form feed), U+000D (carriage return, outside a
  `\r\n`), U+0085 (next line), U+2028 (line separator) or U+2029 (paragraph
  separator). An editor may show each as the end of a line while rustc reads
  the rest as comment, so the rest would look like code;
- a line with a bidirectional control character in it, U+202A to U+202E or
  U+2066 to U+2069, which rustc refuses in a comment;
- a blank first or last line, empty or only whitespace, since ritual writes
  the blank line after the header itself;
- an empty header, `""`: leave `header` out for none;
- a `header` that isn't one string, such as a list of lines.

### Bundles

A bundle groups named child tasks under one command, built with
`Task::group` in place of `Task::new`. It is imported exactly like any other
task, and bundles nest.

### Ritual's own commands are a bundle too

`create`, `regenerate`, `new`, `import`, `remove` and `migrate` come from the
bundle `rituals-core`, imported under the key `ritual`, and so does `add`, the
old name of `create`. A new project's command line is also called `ritual`, so
those commands appear directly: `cargo ritual create`, not `cargo ritual ritual
create`. If you name your command line something else, with
`ritual new demo --cli acme`, they stay grouped: your tasks run as
`cargo acme <task>` and ritual's as `cargo acme ritual create`.

The rule behind this, and what happens when two commands would share a name,
is in [the design](.docs/design.md#bundles-and-the-top-level).

## Everyday operations

### Add a task to a project

Run this anywhere inside the project:

```sh
cargo ritual create lint
```

```text
created .rituals/lint/Cargo.toml
created .rituals/lint/src/lib.rs
updated Cargo.toml
updated ritual/Cargo.toml
updated ritual/src/main.rs (tasks: ritual, lint)
next: edit .rituals/lint/src/lib.rs, then run cargo ritual lint
```

It scaffolds `.rituals/lint`, adds it to the workspace and to the CLI crate's
manifest, and regenerates. Edit `.rituals/lint/src/lib.rs`, then run
`cargo ritual lint`. A run that is refused or fails leaves the project as it
found it.

To put the task in a subdirectory, give a path below `.rituals/`:

```sh
cargo ritual create .rituals/private/lint
```

The path is read from where you are, as a shell reads it, so
`cargo ritual create private/lint` from inside `.rituals/` means the same
place. Its last part, `lint`, is the task's name. A path that does not lead
below `.rituals/` is refused, and so is one that leads into a ritual already
there, such as `.rituals/lint/inner`: a ritual's directory is its crate, not a
subdirectory to arrange.

**Where rituals live.** A project's own rituals live in `.rituals/`: one
directory, in every project. Subdirectories of `.rituals/`, at any depth, are
yours to arrange (`.rituals/private/lint`), and ritual reads no meaning into
their names. Who a ritual is for is Cargo's own `publish` key in its manifest,
the key Cargo already uses to say whether a crate ships: `publish = false`
keeps it private to the project, and leaving it out shares it. `create` writes
`publish = false` unless you give `--public`, so a ritual is never published by
accident; remove the key when you want to share one.

A shared ritual may live anywhere. A repository whose product is task crates
keeps each where its own layout puts it, `lints/greet` say, and runs it on
itself the way any other project would: `cargo ritual import greet --path
lints/greet`, and `regenerate` reads it there. In 0.2, `remove` deletes the
crate's directory along with the import, as it does any ritual's, so in a
repository like that, take the import out by hand, or let git give the
directory back. From 0.3, `remove` leaves a shared ritual's directory where it
is. A private ritual belongs in `.rituals/`: 0.2 doesn't check that, and 0.3
will ([#61](https://github.com/hexlace/ritual/issues/61)).

One Cargo rule to know when you group rituals. A `.rituals/*` glob in
`[workspace] members` also matches a grouping directory that has no manifest
of its own, and Cargo then refuses to load the workspace. List that directory
under `exclude`, or list the members explicitly, as `create` writes them. A 0.1
project that already did this in `tasks/` needs nothing more: `migrate` moves
the `exclude` entry with the group, so `tasks/group` becomes `.rituals/group`.

A project made by ritual 0.1 keeps its tasks in `tasks/`, and they keep
working there. [`cargo ritual migrate`](#move-a-01-project-into-rituals)
moves them.

### Import a task from somewhere else

Run this anywhere inside the project. The crate comes from the registry by
default, and `@` picks a version other than the newest:

```sh
cargo ritual import acme-linting@1.2.0 lint
```

The second word is the key the task answers to, so this one runs as
`cargo ritual lint`. Without it, the key is the crate's name.

A crate in a git repository takes `--git`, with at most one of `--branch`,
`--tag` or `--rev`:

```sh
cargo ritual import acme-linting lint --git https://github.com/acme/rituals --tag v1.2.0
```

A crate in a directory takes `--path`:

```sh
cargo ritual import lint --path ../lint
```

The dependency's path is Cargo's: the shortest relative path from the CLI
crate to the task, whether you typed it relative or absolute. When the two
share nothing below the filesystem root, that path would climb all the way to
`/` and back down, so ritual writes the task's absolute path instead.

`import` adds the dependency to the CLI crate, lists its key in `tasks`, and
regenerates, so the task runs as soon as it finishes. It refuses a crate that
is not a task, or a task built on another `rituals` than the project uses,
whether another release or the same release from another source, and whether
the crate depends on it directly or through a crate whose task it re-exports.
A refusal leaves the project as it found it.

To write a task crate that several projects can share, run this where the
crate can build on its own: outside any Cargo workspace, or inside an ordinary
package that declares no `[workspace]`:

```sh
ritual create lint
```

It takes a bare name, makes the crate in the current directory, and ends by
printing the `import` command to run in a project, with the crate's path
filled in. It takes `--public` here too. Inside a Cargo workspace that is not
your project's, a crate would not build on its own, so `create` refuses there
and says what to run instead.

### Remove a task

Run this anywhere inside the project, with the task's key in
`[package.metadata.ritual] tasks`, or with the crate it imports:

```sh
cargo ritual remove lint
```

`remove` takes the key out of `tasks`, regenerates the command line, and only
then removes the dependency line, the order the build needs. If the task is a
crate in your workspace, as `create` creates, it also removes its `members`
entry and deletes its directory. A path dependency outside the workspace
loses only its dependency line: its directory stays where it is. Nothing is
committed for you. Look at the change, and commit it when it is what you
meant.

It refuses, and leaves the project as it found it, `Cargo.lock` included, when:

- the name is neither a key nor a crate one of them imports, or the crate is
  imported by more than one key (remove one by its key);
- the task imports `rituals-core`, the bundle of ritual's own commands,
  whatever its key (`ritual` unless you renamed it), since nothing could put
  it back;
- the task has a directory to delete and git cannot give back everything in
  it. That means the project is not a git repository, the directory is or
  holds a git repository of its own, a submodule included, or it holds files
  that are uncommitted, untracked or ignored; the refusal names them. A
  directory that is a symbolic link is deleted as the link alone, so it is
  the link that has to be committed;
- the directory holds files git has been told not to look at, with
  `--assume-unchanged` or `--skip-worktree`, or files stored through a
  `filter` other than Git LFS's, since `git status` can call those clean
  while git could not give back what is on disk;
- the directory is in a git repository other than the project's, such as
  one a symbolic link leads into;
- another crate depends on the task's directory in any way, optionally or
  not, whether it is in the workspace or outside it, or builds from a file
  in it;
- the directory holds other workspace members, lies outside the workspace
  (through a symbolic link included), or is the only entry in
  `default-members`;
- it is the last match of a glob in `members` or `default-members`, which
  Cargo would then read as a path that does not exist (add an explicit
  member, or remove the glob);
- a `[patch]`, `[replace]` or `[workspace.dependencies]` entry, or a
  `paths` or `[patch]` setting in Cargo's configuration, points into the
  directory, since Cargo reads those whether or not anything uses them.
  That is the configuration a build reads from the workspace root, from any
  member's directory, from where you run `remove`, or from any directory
  under the root holding a `.cargo/config` or `.cargo/config.toml` that git
  tracks or would track by that name, and every file it includes; an
  `include` of a file in the directory refuses too, unless it is
  `optional`. [The design](.docs/design.md#what-remove-does) lists what
  this does not reach.

A path points into the directory however it is spelled, as long as Cargo
would reach the directory through it: in another case on a file system that
ignores case, or through a symbolic link.

If anything fails while `remove` is writing manifests or regenerating, the
project is put back as it was. The directory's deletion comes last, after
that, and is not undone; git gives back anything it deleted, and if the
deletion fails partway the message says how, in a command that works from
anywhere in the project.

### Move a 0.1 project into `.rituals/`

Ritual 0.1 put a project's tasks in `tasks/`. From 0.2 they go in `.rituals/`
([where rituals live](#add-a-task-to-a-project)), and `cargo ritual migrate`
moves a project that has them in `tasks/`. A project with its tasks in
`tasks/` keeps building and running on 0.2 until you do, so there is no hurry.

To upgrade:

1. Set `rituals` under `[workspace.dependencies]` in the workspace's
   `Cargo.toml`, and `rituals-core` in the CLI crate's `Cargo.toml`
   (`ritual/Cargo.toml`, where it is written `ritual = { package =
   "rituals-core", ... }`), to the new release. Both: tasks built on `rituals`
   0.1 do not fit a bundle built on 0.2, and the command line will not compile
   until both match.
2. Run `cargo build`, so `Cargo.lock` follows, and commit everything.
3. Run `cargo ritual migrate`.
4. Review the changes with `git status` and `git diff`, and commit them.

A task made from 0.2 on is private unless you say otherwise: `create`, and
`add` with it, writes `publish = false` into the new task's manifest unless you
give `--public`, which 0.1's `add` never did. Give `--public` for a ritual you
mean to publish, or remove the key from its manifest later
([where rituals live](#add-a-task-to-a-project)).

`migrate` is for any release's change to the layout. It runs every migration
that applies, oldest first, and stores nothing, so there is no version to keep
in step and a project that needs nothing is told `nothing to migrate`. It runs
from the new version, which is why the bump comes first. Migrations so far:
from `tasks/` to `.rituals/`.

For each workspace member under `tasks/` that is a task, it:

- moves the directory to the same place under `.rituals/`, ignored files
  included, once git would see every file there as it does now (see below);
- changes the workspace's `members`, `default-members` and `exclude`, keeping a
  glob a glob (`tasks/*` becomes `.rituals/*`) and keeping an explicit list
  explicit, each entry changed where it stands. An `exclude` entry for a
  directory that groups tasks moves with them, so `tasks/group` becomes
  `.rituals/group`, and stays in `tasks/` as well only while something else is
  left in the group;
- changes the `path` of every dependency on a moved task in every manifest
  Cargo reads, crates outside the workspace included, not only the CLI crate's,
  since tasks can depend on each other and a crate Cargo reaches through an
  optional dependency can depend on a task: `[dependencies]` and the other
  dependency tables, `[workspace.dependencies]`, `[patch]`, `[replace]`, and
  the other places Cargo reads a path. A path that still leads where it led,
  such as a task's `../greet` to a task that moved beside it, is left as you
  wrote it;
- leaves `tasks/` in place when something that is not a task is still in it,
  and says what is left.

It never writes `publish`: 0.1 wrote none, so who a task is for is not
something `migrate` can know.

It edits manifests in place, so your comments and formatting stay. It then
checks that Cargo still reads the project, and prints what it did, then every
other file in the repository that still mentions `tasks/`, such as a CI
workflow or a script, which it does not edit:

```text
moved tasks/greet to .rituals/greet
moved tasks/shout to .rituals/shout
updated Cargo.toml ([workspace] members `tasks/greet` is now `.rituals/greet`)
updated Cargo.toml ([workspace] members `tasks/shout` is now `.rituals/shout`)
updated ritual/Cargo.toml ([dependencies] greet path `../tasks/greet` is now `../.rituals/greet`)
updated ritual/Cargo.toml ([dependencies] shout path `../tasks/shout` is now `../.rituals/shout`)
deleted tasks/ (empty once its tasks moved out)
.github/workflows/ci.yml still mentions tasks/
next: review the changes with git status and git diff, then commit them
```

Nothing is committed for you.

It only runs where git can give everything back, and refuses before it writes
anything when:

- the project is not in a git repository, or the work tree has changes that
  are not committed or files that are not tracked (files git ignores do not
  count here, and move with their task). A project with nothing to migrate is
  told so whatever its work tree holds;
- git would see a file under a task differently at its new place. Git decides
  by path whether to ignore a file, which attributes to give it and whether
  the sparse checkout includes it, so a commit after the move could leave out
  a file that is committed now (a rule such as `.*` ignores `.rituals/`),
  add a file that is ignored now (a rule that names `tasks/greet/.env`), or
  store a file through another filter (a `.gitattributes` rule for Git LFS
  that names `tasks/`). The same goes for a file that would be outside a
  sparse checkout, and for a tracked file git has been told not to look at
  (`assume-unchanged` or `skip-worktree`), whose edits a commit would carry
  without `git status` showing them. The check is for the rules your project
  carries, its `.gitignore` and `.gitattributes` files; configuration outside
  the repository is yours to keep in step. An ignore file inside a task moves
  with it and counts at its new place. The refusal names the file and the
  rule, and what to change;
- a task's directory holds other workspace members, or a git submodule, or
  its destination in `.rituals/` is taken, or `.rituals` is a file;
- a path in a manifest reaches a task through a symbolic link or another
  spelling of its directory, so there is no telling how to repoint it;
- a manifest that needs one of those edits is one git does not track, such as
  a crate outside the workspace in a directory git ignores, since git could not
  give its old text back. Commit it, or take the path out of it.

If anything fails while it is moving and editing, the project is put back as
it was, ignored files included, and the failure says so. If a move cannot be
undone, the message names the directory and, when it is safe, the `mv` command
that puts it back, which works from anywhere. It offers none when something
else now stands where the directory belongs, because `mv` would put one inside
the other. The run's last steps come after that, and cannot
undo it: deleting the empty directories and searching for files that mention
`tasks/`. If one of them fails, `migrate` says what failed and that every task
has already moved and Cargo reads the project as it should.

### Inside a project, use `cargo ritual`

`cargo ritual` works from any directory inside the project. The global
`ritual` carries `create`, `regenerate`, `import`, `remove`, `migrate` and
`add` too, but they refuse in your project: use `cargo ritual create`.
`add` is `create`'s old name: it still works in 0.2.0, says on standard
error that it is deprecated, and goes in 0.3.0.

### When Cargo cannot run

Every command but `regenerate` first asks Cargo where it is, with
`cargo locate-project`, using the `cargo` that started it under
`cargo ritual`, and otherwise the first `cargo` on `PATH`. When that `cargo`
cannot answer, such as a toolchain manager's shim with no toolchain set for
the directory, the command stops before it writes anything and prints what
the `cargo` said:

```text
ritual: cargo locate-project failed: <what that cargo printed>
```

`regenerate` reads the project with `cargo metadata` instead, and stops the
same way, with `cargo metadata failed:` and that `cargo`'s words.

Only Cargo saying it found no `Cargo.toml` at or above the directory counts
as being outside any project, so a `cargo` that cannot run never leads
`new` or `create` to scaffold, or another command to say the project is not
its own.

## Where next

- [`rituals` on docs.rs](https://docs.rs/rituals) covers writing tasks and
  bundles.
- [`.docs/design.md`](.docs/design.md) explains why ritual is shaped the way
  it is, and [`.docs/crates.md`](.docs/crates.md) shows how its crates divide
  the work.
- [Releases](https://github.com/hexlace/ritual/releases) lists what changed
  in each release.
- [`contributing.md`](contributing.md) covers working on ritual itself.

## Contributing

Contributions will be welcome, but issues and pull requests aren't open to
them yet: the process for them is still being worked out.

## Versions

Ritual follows [Semantic Versioning](https://semver.org/), and every one of
its crates is released at the same version, together.

Ritual needs a recent stable Rust. The minimum supported version is the
`rust-version` each crate declares. Raising it is not a breaking change, and
it happens in a minor release.

## License

MIT. See [license.md](license.md).
