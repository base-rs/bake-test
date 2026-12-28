# `bake-test`

Reusable Bake tasks for running Rust tests and testing downstream repositories against local Cargo workspace packages.

## Motivation

Rust provides a good test runner through Cargo, but it does not provide a shared way to prepare project resources or exercise selected downstream crates. This package gives Rust projects a consistent `bake test`, `bake test:coverage`, `bake test:external`, and `bake test:coverage:consumers` interface while keeping Cargo and cargo-llvm-cov as the test runners.

## Usage

Add the task crate to the private `bake/` package:

```sh
cargo bake --regenerate
cargo add --manifest-path bake/Cargo.toml bake-test
cargo bake --regenerate
```

In `bake/Cargo.toml`, prefix the requirement `cargo add` writes with `>=`, an open-ended minimum, so that the task package and the task libraries it links keep resolving to one copy of each. Projects that depend on `base-project` already link `bake-test` through it and do not need to add it.

Then run the workspace tests:

```sh
cargo bake test
cargo bake test:coverage
cargo bake test:external
cargo bake test:coverage:consumers
```

The coverage task runs documentation tests unless the selected packages have no library to test, and requires 100% measured source-region coverage for the selected workspace test configuration. Regions inside `unreachable!()` calls, and those of a function whose body is only `match self {}`, which the compiler has proved cannot run, are excluded automatically. It reports uncovered source locations when the gate fails. Install `cargo-llvm-cov` first; see the [Rust Testing guide](context/testing.md) for feature selection and architecture notes. Use `--package name` to limit a workspace run to one package.

As a last resort, a package can exclude from the gate a file whose code cannot run in CI, such as raw device or platform calls. List each file in the package's `Cargo.toml` with a reason:

```toml
[[package.metadata.bake.test.coverage.exclude]]
path = "src/xr.rs"
reason = "Raw OpenXR runtime calls; needs a headset runtime."
```

The coverage summary always lists each excluded file with its reason and size. See [Excluding files](context/testing.md#excluding-files) for the rules.

Configure downstream repositories in the root `Cargo.toml`:

```toml
[[workspace.metadata.bake.test.external]]
repository = "https://github.com/socketry/downstream-project"
branch = "main"
```

`cargo bake test:external --name NAME` tests only the repository with that checkout name: its `name` in the metadata, or else the last segment of its repository URL. `cargo bake test:external:list` prints the checkout names as a JSON array on one line, so that CI can test each repository in a job of its own.

`test:coverage:consumers` runs this workspace's tests and the downstream repositories' under cargo-llvm-cov, in parallel, and reports the code this workspace's tests cover but no downstream repository's tests reach. It reports and does not gate; see [Consumer coverage](context/testing.md#consumer-coverage).

See the [Rust Testing guide](context/testing.md) for the `test:before` hook, checkout reuse, Cargo patching, and canonical GitHub Actions workflows.

## Releasing

Prepare a release with `cargo bake cargo:release:patch` (or `minor`, `major`, or `bump --version X.Y.Z`) from a clean checkout of `main`; it bumps the version, commits, validates the candidate, and opens the pull request. Merging the pull request releases it: GitHub Actions publishes the packages, tags the commit, and creates the matching GitHub Release from `releases.md`. Follow the shared [Releasing skill](https://github.com/base-rs/base-project/blob/main/context/releasing.md) for the standard process.

## Releases

<!-- bake-readme:releases:start -->

See [releases.md](releases.md) for the full release history.

### v0.4.3

- Run the canonical test workflow on Linux, and add macOS or Windows only for code that runs only there, with a comment saying what each covers. ([#63](https://github.com/base-rs/bake-test/pull/63))
- Publish each release when its pull request merges, using Bake Cargo 0.15.0, and run the canonical `test.yml` for merge queue entries. ([#62](https://github.com/base-rs/bake-test/pull/62))

### v0.4.2

- Exclude the regions of a function whose body is only an empty match on self from coverage. ([#60](https://github.com/base-rs/bake-test/pull/60))

### v0.4.1

- Follow a changed external branch or tag in a reused checkout. ([#58](https://github.com/base-rs/bake-test/pull/58))
- Quote an invalid consumer argument value in its error, correct the cargo-llvm-cov 0.7 pattern note, and select external repositories by reference. ([#57](https://github.com/base-rs/bake-test/pull/57))

<!-- bake-readme:releases:end -->

## See Also

- [Bake](https://github.com/base-rs/bake)
- [Bake Cargo](https://github.com/base-rs/bake-cargo)

## Contributing

Please open an issue or pull request on [GitHub](https://github.com/base-rs/bake-test).

### Agent Context

Run `cargo bake agent:context:install` to install shared context and skills. Read `.agents/context/index.md` to find relevant guides, follow `agents.md` if present, and apply skills under `.agents/skills/`. The installer preserves repository-owned `agents.md`; it does not create or regenerate that file.
