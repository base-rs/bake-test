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

The coverage task runs documentation tests unless the selected packages have no library to test, and requires 100% measured source-region coverage for the selected workspace test configuration. Regions inside `unreachable!()` calls, and those of a function whose body is only an empty `match` on `self` or, behind a reference or smart pointer, `*self`, which the compiler has proved cannot run, are excluded automatically. It reports uncovered source locations when the gate fails. Install `cargo-llvm-cov` first; see the [Rust Testing guide](context/testing.md) for feature selection and architecture notes. Use `--package name` to limit a workspace run to one package.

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

### v0.4.1

- Follow a changed external branch or tag in a reused checkout. ([#58](https://github.com/base-rs/bake-test/pull/58))
- Quote an invalid consumer argument value in its error, correct the cargo-llvm-cov 0.7 pattern note, and select external repositories by reference. ([#57](https://github.com/base-rs/bake-test/pull/57))

### v0.4.0

**Breaking changes**

- an external entry, `[[workspace.metadata.bake.test.external]]` or `[[package.metadata.bake.test.external]]`, with a key other than `repository`, `branch`, `name`, `patch`, `coverage`, or `arguments` now fails `test:external`, `test:external:list`, and `test:coverage:consumers` with an error naming the key, where it was ignored, so that a mistyped key such as `patches` cannot silently leave a repository unpatched; remove or correct the key. ([#54](https://github.com/base-rs/bake-test/pull/54))
- checkout names that start with a hyphen, explicit or derived from the repository URL, are now rejected; set a `name` that does not. The `bake` requirement is now `>=0.29`. ([834d3a2](https://github.com/base-rs/bake-test/commit/834d3a28f982af5aa1a78439cd003bc494f491f1))

**Changes**

- Accept any `bake` from 0.20, without an upper bound, so that a task package and the task libraries it links keep resolving to one `bake` when a new major version is released, rather than registering tasks with two.
- Recommend an open-ended minimum requirement when adding `bake-test` to a task package, and note that projects using `base-project` already link it.
- Add `test:coverage:consumers`, which reports the code this workspace's tests cover but no downstream repository's tests reach. ([#54](https://github.com/base-rs/bake-test/pull/54))
- Add `test:external:list`, which prints the configured downstream repositories' checkout names as a JSON array, and `test:external --name`, which tests one of them, and test each repository in a job of its own in the canonical external workflow; this raises the minimum `bake` to 0.29, and rejects checkout names that start with a hyphen (#53). ([834d3a2](https://github.com/base-rs/bake-test/commit/834d3a28f982af5aa1a78439cd003bc494f491f1))
- Give every step of the canonical test and external workflows a timeout, 5 minutes, or 10 for the coverage run and the downstream tests, so that a stalled step fails in minutes rather than at its job's timeout. ([#52](https://github.com/base-rs/bake-test/pull/52))
- Update bake to 0.30 and bake-cargo to 0.14, and drop the conversion allowance. ([#51](https://github.com/base-rs/bake-test/pull/51))
- Build the test hooks from closures, so they compile with bake 0.30's Task::new. ([#50](https://github.com/base-rs/bake-test/pull/50))
- Update the task tooling to bake 0.25, bake-cargo 0.13.1, and base-project 0.1.16. ([#49](https://github.com/base-rs/bake-test/pull/49))
- Run tasks with bake::main(), which reports errors through base-console. ([#48](https://github.com/base-rs/bake-test/pull/48))
- Accept any `bake` from 0.20, without an upper bound. ([#47](https://github.com/base-rs/bake-test/pull/47))

### v0.3.12

- Install the Bake launcher from the separate `cargo-bake` package in the canonical workflows, and start new caches for the jobs that install it, since caches holding `cargo-bake` installed from `bake` block installing it from `cargo-bake`.

<!-- bake-readme:releases:end -->

## See Also

- [Bake](https://github.com/base-rs/bake)
- [Bake Cargo](https://github.com/base-rs/bake-cargo)

## Contributing

Please open an issue or pull request on [GitHub](https://github.com/base-rs/bake-test).

### Agent Context

Run `cargo bake agent:context:install` to install shared context and skills. Read `.agents/context/index.md` to find relevant guides, follow `agents.md` if present, and apply skills under `.agents/skills/`. The installer preserves repository-owned `agents.md`; it does not create or regenerate that file.
