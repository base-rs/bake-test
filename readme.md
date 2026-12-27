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

The coverage task runs documentation tests unless the selected packages have no library to test, and requires 100% measured source-region coverage for the selected workspace test configuration. Regions inside `unreachable!()` calls are excluded automatically. It reports uncovered source locations when the gate fails. Install `cargo-llvm-cov` first; see the [Rust Testing guide](context/testing.md) for feature selection and architecture notes. Use `--package name` to limit a workspace run to one package.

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

Prepare a release with `cargo bake cargo:release:patch` (or `minor`, `major`, or `bump --version X.Y.Z`) from a clean checkout of `main`; it bumps the version, commits with the `Release: vVERSION` trailer, validates the candidate, and opens the pull request. After review and merge, GitHub Actions publishes the release when the configured `crates-io` environment approves it. Follow the shared [Releasing skill](https://github.com/base-rs/base-project/blob/main/context/releasing.md) for the standard process.

## Releases

<!-- bake-readme:releases:start -->

See [releases.md](releases.md) for the full release history.

### v0.3.12

- Install the Bake launcher from the separate `cargo-bake` package in the canonical workflows, and start new caches for the jobs that install it, since caches holding `cargo-bake` installed from `bake` block installing it from `cargo-bake`.

### v0.3.11

- Skip documentation tests in `test:coverage` when the selected workspace packages have no `lib`, `rlib`, or `proc-macro` target, so that the task works in a workspace of binaries, such as a Cargo subcommand with a private task package, instead of failing because `cargo test --doc` finds no library. Libraries with `doctest = false`, and selections other than a workspace member's exact name, still run them as before.

### v0.3.10

- Add `--nextest true` to `test:coverage`, which runs the test targets under `cargo llvm-cov nextest`, so that a large workspace's test binaries run in parallel and can record per-test times. Documentation tests still run through `cargo test --doc`.

<!-- bake-readme:releases:end -->

## See Also

- [Bake](https://github.com/base-rs/bake)
- [Bake Cargo](https://github.com/base-rs/bake-cargo)

## Contributing

Please open an issue or pull request on [GitHub](https://github.com/base-rs/bake-test).

### Agent Context

Run `cargo bake agent:context:install` to install shared context and skills. Read `.agents/context/index.md` to find relevant guides, follow `agents.md` if present, and apply skills under `.agents/skills/`. The installer preserves repository-owned `agents.md`; it does not create or regenerate that file.
