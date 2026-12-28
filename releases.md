# Releases

## v0.4.3

- Run the canonical test workflow on Linux, and add macOS or Windows only for code that runs only there, with a comment saying what each covers. ([#63](https://github.com/base-rs/bake-test/pull/63))
- Publish each release when its pull request merges, using Bake Cargo 0.15.0, and run the canonical `test.yml` for merge queue entries. ([#62](https://github.com/base-rs/bake-test/pull/62))

## v0.4.2

- Exclude the regions of a function whose body is only an empty match on self from coverage. ([#60](https://github.com/base-rs/bake-test/pull/60))

## v0.4.1

- Follow a changed external branch or tag in a reused checkout. ([#58](https://github.com/base-rs/bake-test/pull/58))
- Quote an invalid consumer argument value in its error, correct the cargo-llvm-cov 0.7 pattern note, and select external repositories by reference. ([#57](https://github.com/base-rs/bake-test/pull/57))

## v0.4.0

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

## v0.3.12

- Install the Bake launcher from the separate `cargo-bake` package in the canonical workflows, and start new caches for the jobs that install it, since caches holding `cargo-bake` installed from `bake` block installing it from `cargo-bake`.

## v0.3.11

- Skip documentation tests in `test:coverage` when the selected workspace packages have no `lib`, `rlib`, or `proc-macro` target, so that the task works in a workspace of binaries, such as a Cargo subcommand with a private task package, instead of failing because `cargo test --doc` finds no library. Libraries with `doctest = false`, and selections other than a workspace member's exact name, still run them as before.

## v0.3.10

- Add `--nextest true` to `test:coverage`, which runs the test targets under `cargo llvm-cov nextest`, so that a large workspace's test binaries run in parallel and can record per-test times. Documentation tests still run through `cargo test --doc`.

## v0.3.9

- Require `bake` 0.20 or later, instead of any 0.x version, so that Cargo resolves this crate to the same `bake` as a task package that requires `bake` 0.20.2. In a workspace whose `rust-version` is below the 1.88 that `bake` 0.20.2 declares, Cargo resolved the old requirement to `bake` 0.19.2, which declares none, and the task package failed to compile against two `bake` versions.

## v0.3.8

- Declare Rust 1.88 as the minimum supported version in `rust-version`, as required by the let-chains in this crate and in `bake` 0.20.

## v0.3.7

- Add a `license` job to the canonical `test.yml`, which runs `license:check` on the pull request's head commit with its full history, and require it in the `test-result` aggregate, so a missing or stale license header fails the pull request that introduces it rather than changing sources in a release.

## v0.3.6

- Add a `minimum-rust` job to the canonical `test.yml`, which reads `rust-version` from the root `Cargo.toml` and checks every publishable package with that toolchain, and require it in the `test-result` aggregate.

## v0.3.5

- Let a package exclude specific files from the coverage gate under `[[package.metadata.bake.test.coverage.exclude]]`, each with a required `reason`. The task rejects missing reasons, missing files, and duplicate entries, and always lists each excluded file with its reason and size in regions and lines.

## v0.3.4

- Update package metadata and repository links for the `base-rs` organization.

## v0.3.3

- Publish as `bake-test` from `core-rs/bake-test`; update imports to `bake_test`.
- Require a `Release: vVERSION` Git trailer on the final release commit; version changes alone no longer trigger publication.

## v0.3.2

- Use Cargo-selected dependency versions and generated task links in setup instructions.

## v0.3.1

- Adopt `socketry-project` 0.3.7 for shared project tasks and Markdown normalization.
- Require the aggregate test and coverage result for pull request merges.
- Document the canonical aggregate test gate and current coverage dependency.

## v0.3.0

- Enforce complete source-region coverage, excluding regions inside invariant-only `unreachable!()` calls.

## v0.2.3

- Exclude uncovered, single-line `unreachable!("reason")` expressions from measured coverage automatically.

## v0.2.2

- Declare compatibility with the Bake 0.x API so task libraries can share one task registry when upgrading to crate-derived task namespaces.

- Document how to install and discover dependency context and skills.

- Assert external test runs refresh each checkout's Cargo lockfile.

## v0.2.1

- Use the shared `socketry-project` Releasing skill for the standard release process and remove references to the duplicate Bake Cargo publishing context.

## v0.2.0

- Add a Bake task for 100% line coverage with missing-line output.

## v0.1.2

- Update downstream lockfiles after applying local workspace patches.

## v0.1.1

- Fix the Bake task name so `cargo bake test` invokes the workspace test task.

## v0.1.0

- Add standard Rust test and downstream compatibility tasks for Bake.
