# Rust Testing Tasks

Add `bake-test` as a dependency of the private `bake/` package and regenerate its task links:

```sh
cargo bake --regenerate
cargo add --manifest-path bake/Cargo.toml bake-test
cargo bake --regenerate
```

In `bake/Cargo.toml`, prefix the requirement `cargo add` writes with `>=`, an open-ended minimum, so that the task package and the task libraries it links keep resolving to one copy of each. Projects that depend on `base-project` already link `bake-test` through it and do not need to add it.

The package registers `test`, `test:coverage`, `test:external`, `test:external:list`, and `test:coverage:consumers` tasks. `test` runs `cargo test --workspace --locked`; `test:external` runs Cargo tests in the selected downstream repositories without `--locked`, because the lockfiles need to resolve local path patches, and `test:external:list` lists those repositories; `test:coverage:consumers` reports which of this workspace's code its own tests cover but no downstream repository's tests reach.

## Coverage

Install `cargo-llvm-cov` and run the Bake coverage task:

```sh
rustup component add llvm-tools-preview --toolchain stable
cargo +stable install cargo-llvm-cov --locked
rustup run stable cargo bake test:coverage
```

Run the task with the same toolchain that has `llvm-tools-preview`. If another Rust installation such as Homebrew's `cargo` comes first on `PATH`, plain `cargo bake` may use that compiler and fail to find the Rustup component.

The task calls the optional `test:before` hook once, runs documentation tests with Cargo, then runs workspace tests under `cargo-llvm-cov`. It skips documentation tests when the selected workspace packages have no `lib`, `rlib`, or `proc-macro` target, such as in a workspace of binaries, where `cargo test --doc` would fail; a package selection that does not name a workspace member exactly still runs them. It reports each uncovered source region and fails if any measured region remains uncovered. Regions with identical source spans are merged across function instantiations; distinct source spans remain separate, including spans on the same line. The task covers the whole workspace by default; use `--package name` to limit coverage to one package. Coverage uses the default feature set unless `--all-features true` or one or more repeatable `--features name` arguments are supplied. Choose one feature configuration per invocation; the task rejects combining `--all-features` and `--features`.

### Running tests with nextest

By default the test targets run under `cargo llvm-cov`, which runs Cargo's test harness one test binary at a time. A large workspace whose binaries take long can pass `--nextest true` to run them under `cargo llvm-cov nextest` instead. [cargo-nextest](https://nexte.st) runs every test in a process of its own and keeps the runner's cores busy across binaries, and it can write per-test times as JUnit XML. Coverage is measured as before: each process writes its own profile, and the report merges them. Documentation tests still run first through `cargo test --doc`, since nextest does not run them; as without `--nextest true`, they are not counted towards coverage.

Install the runner alongside the coverage tool, and select a profile from the project's `.config/nextest.toml` with `NEXTEST_PROFILE`:

```sh
cargo install cargo-nextest --locked
NEXTEST_PROFILE=ci cargo bake test:coverage --nextest true
```

In GitHub Actions, `taiki-e/install-action` installs a prebuilt `cargo-nextest` in seconds.

Do not configure nextest `retries` in the profile the coverage task uses: a test that fails and then passes on a retry passes the run, so a flaky test, and the regions only its failing attempt would have reached or missed, can pass the coverage gate unnoticed. Nextest also fails when the selection has no tests to run, such as a `--package` without tests, where Cargo's harness passes; set `NEXTEST_NO_TESTS=pass` if that is expected. Tests that share state through the process, such as a global initialized by another test, or that rely on running one binary at a time, such as a fixed port or path shared between binaries, need fixing or a nextest [test group](https://nexte.st/docs/configuration/test-groups/) first. Compare the uncovered regions with and without `--nextest true` before switching: code that runs only because another test in the same process changed global state is not run when every test has a process of its own. A common case is a `log` macro's arguments, which are evaluated only when the maximum log level allows them: a test that raises it with `log::set_max_level` covers the arguments of every other test running in its process, by chance and order, but only its own under nextest. Raise the level in each test that relies on it, or in a shared test helper they all call.

### Invariant-only `unreachable!()` calls

Rust checks local type-level impossibilities, such as exhaustive matches over closed enums. It does not generally prove runtime invariants that depend on relationships between values, parser behavior, or upstream code. An `unreachable!()` is a runtime assertion that panics if that invariant is violated; it is not proof that the branch cannot occur.

Regions inside an `unreachable!()` invocation are excluded from coverage, including multiline invocations. This exclusion is automatic and does not need a marker. It applies only to Rust source regions contained within the macro call; other uncovered code on the same line remains measured. The source scan ignores strings and comments.

Coverage uses the source regions reported by LLVM without classifying regions by their source text. A reported region remains measured even if its span contains only a delimiter or a macro name: LLVM can map executable behavior to such a span, including a branch outcome mapped to a closing brace. Inspect an uncovered region and the behavior represented by its mapping; do not exclude it solely because its span looks syntactic.

If `cargo-llvm-cov` reports a genuinely invariant-only `unreachable!()` call, include its reason in the panic message:

```rust
_ => unreachable!("Only JSX events can be mismatched here")
```

The macro asserts that the path should not be reached; it does not prove that the invariant is correct. Use `unreachable!()` only after checking the invariant against supported inputs. Test valid inputs and the boundary that establishes the invariant; do not manufacture an impossible private state solely to execute the panic. All other source-backed regions must reach 100% coverage.

### Uninhabited functions

A type with no values, such as `enum Never {}`, may still need a trait's methods, and generic code that is instantiated with it instantiates them too, so LLVM reports them; but none can be called, since calling one needs a value of the type. Such a method's regions, starting with its entry region, which LLVM spans over the signature, stay uncovered. Write its body as an empty `match` on `self`:

```rust
impl Streamable for NotStreamable {
    fn stream(self) -> impl Future<Output = ()> {
        async move { match self {} }
    }
}
```

The regions of a function whose body is only `match self {}`, alone or as all of an `async` or `async move` block, with nothing else in it but whitespace and comments, are excluded from coverage. This exclusion is automatic and does not need a marker, because it rests on the compiler, not on the author: an `unreachable!()` asserts a runtime invariant, which the compiler does not check and which may be wrong, while an empty match on `self` is a compile-time proof. It compiles only when `self` is taken by value and its type has no values, since Rust rejects an empty match on a reference or a smart pointer such as `Box<Self>`, so the function cannot run. Anything else stays measured, including a match on `*self`, which can dereference a type with values.

Only the function's entry region, which LLVM starts at its visibility, its qualifiers, a macro template's metavariables such as `$vis`, or `fn`, and the regions in its body are excluded: not its attributes, not a region strictly inside its signature, which a macro may have reused in code of its own, and nothing outside the function. Report lines count these functions separately, each once however many instantiations it has: `excluded: 2 unreachable regions, 1 uninhabited function, 1 file`. The proof covers the function as written; an attribute or procedural macro that rewrites it into code that can run, keeping its spans, has that code excluded too.

### Excluding files

Some code cannot run in CI, for example raw calls into a headset runtime, a window system, or audio hardware. As a last resort, a package can exclude specific files from the gate in its own `Cargo.toml`:

```toml
[[package.metadata.bake.test.coverage.exclude]]
path = "src/xr.rs"
reason = "Raw OpenXR runtime calls; needs a headset runtime."
```

Exclusion is not a convenience; the default answer to uncovered code is a test. Keep logic out of excluded files: put only the untestable calls in a dedicated file, keep it thin, and keep the decisions around those calls in covered modules.

- `path` names one existing file, relative to the package directory. It must stay inside the package, without `.` or `..` components. Glob patterns and directories are not supported, so each file carries its own reason and size, and a new file is measured until someone lists it.
- `reason` is required and must not be blank. Explain why the file cannot be tested in CI.
- The task reads the exclusions of every workspace member and fails before running tests if an entry has no reason, names a file that does not exist, or lists the same file twice. A renamed or deleted file therefore cannot leave a stale entry behind.

The task still instruments excluded files. It removes their regions from the gate, then lists every excluded file with its reason and its size from the unfiltered report: its source regions, how many of them ran, and the lines they span. A file that is not compiled in the selected configuration, such as code for another target, is listed with no regions in this run. The listing appears whether the gate passes or fails:

```text
Region coverage passed: 52830/52830 measured source regions covered (excluded: 2 unreachable regions, 1 file)
Excluded files, not counted towards the gate:
  crates/client-quest/src/xr.rs (1124 regions, 0 covered; 651 lines): Raw OpenXR runtime calls; needs a headset runtime.
```

Exclusions are package metadata; there is no workspace-wide list, so each entry sits next to the code it describes.

The canonical GitHub Actions workflow below installs the required Rust components and coverage tool. The task measures the runner's target and feature configuration. If a crate contains architecture-specific code, run the same gate on each supported architecture; each run checks the code compiled for its target.

The coverage task runs documentation tests but does not include them in the coverage report; LLVM doctest coverage is still unstable. It uses the JSON function-region data to enforce 100% of measured source regions. This task measures source regions, not LLVM's separate experimental branch-coverage metric.

## Before-test hook

The `test`, `test:coverage`, `test:external`, and `test:coverage:consumers` tasks call the optional project task `test:before` once before running tests. Use it for resources that need to be prepared for either local or downstream tests, such as downloading fixtures or generating assets:

```rust,ignore
#[bake::task(name = "test:before")]
fn before_test(context: &mut bake::Context) -> bake::Result<()> {
    let status = context.command("make").arg("test-assets").status()?;
    if status.success() {
        Ok(())
    } else {
        Err(bake::Error::new(format!("test asset preparation failed: {status}")))
    }
}
```

The hook is optional. If it is not registered, the test tasks continue without calling it. External checkout and patch preparation happens before the hook; the hook runs once before Cargo tests begin. If no downstream repositories are configured, `test:external` and `test:coverage:consumers` return a message without running the hook.

## External repositories

List selected downstream repositories in the root `Cargo.toml`:

```toml
[[workspace.metadata.bake.test.external]]
repository = "https://github.com/socketry/downstream-project"
branch = "main"
```

For a single-package project, use `[[package.metadata.bake.test.external]]`. An entry accepts `repository`, `branch`, `name`, `patch`, `coverage`, and `arguments`, and the tasks reject any other key, so that a mistyped one fails rather than being ignored. `branch` defaults to `main`. Each repository has a checkout name: the last segment of its repository URL, such as `downstream-project`, or the `name` you set, such as `name = "checkout-name"`, to choose the local checkout directory or avoid a name collision. Names may contain only letters, numbers, dots, underscores, and hyphens, cannot start with a hyphen, and must be distinct. If the list is empty or absent, `test:external` reports that no downstream repositories are configured.

`test:external` tests every configured repository in turn. `--name NAME` tests only the repository with that checkout name, and fails, listing the configured names, when no repository has it. `test:external:list` prints the checkout names, sorted, as a JSON array on one line, such as `["downstream-project"]`, or `[]` when none are configured; nothing else is written to stdout, so CI can expand a matrix from it, as the canonical workflow below does. End the command with `:: output:json` for the same array indented.

The task clones each repository into `external/<name>/` on first use, at the entry's `branch`, which names a branch or a tag, or at `main` when the entry sets none; it cannot name a commit, so pin one with a branch or tag. It records that value in the checkout's own Git configuration as `bake-test.branch`, and later runs follow a change to the entry, not to the checkout. While the entry's `branch` is the recorded one, the task keeps the checkout as it is: it does not fetch, reset, switch branches, or discard local edits, so you can edit the checkout, or switch it to another branch, and rerun, offline too. To update such a checkout, run Git commands inside it. When the entry's `branch` differs from the recorded one, or nothing is recorded, as in a checkout cloned by bake-test 0.4.0 or earlier, and the checkout is not already on the configured branch or tag, the task fetches `origin`'s branches and tags, never pruning a tag, and moves the checkout there, to a branch tracking `origin`'s, resetting a local branch of that name, or to a detached tag, printing a line that says so and discarding only the changes it makes itself, which it then makes again: the root `Cargo.lock`, and in the root `Cargo.toml` added `[patch.crates-io]` entries that give only a `path` and name a package of this workspace or lead into another directory of `external/`. It refuses instead, naming the checkout and what is in the way, when the checkout has any other change, staged or not, untracked files, or commits on its `HEAD`, or on its local branch of the configured name, that no branch of `origin` and no tag holds; and it fails when the fetch does, when the checkout's `remote.origin.fetch` does not map `origin`'s branches, as in a single-branch clone, or when a file Git ignores here is tracked at the configured branch or tag, rather than overwrite it. If the repository does not ignore `target/`, the build output there counts as untracked files; add `/target/` to the checkout's `.git/info/exclude`. A checkout detached at a tag of the configured name counts as already there, even when `origin` has a branch of that name too. Once the checkout is there, the task records the configured value. A checkout that records nothing and cannot be moved, such as one cloned by 0.4.0 or earlier that you switched and edited, is kept where it is, with a warning, as those versions kept it, and the task makes its own changes again; so that such a checkout is not fetched either, the task checks before fetching, besides its changes, what its own refs decide, against `origin` as last fetched: the commits on its `HEAD`; when it already has `origin`'s branch of the configured name, the local branch of that name and its `remote.origin.fetch`; and when it has that branch or the tag, the files Git ignores that the target tracks. To keep a checkout where it is when you change the entry, or to keep such a checkout without the warning, record the entry's new `branch` yourself first, with `git config bake-test.branch <branch>` inside the checkout. If the metadata repository no longer matches the checkout, choose a new `name` or move the old directory yourself.

The task adds this workspace's crates.io-publishable packages to the cloned repository's `[patch.crates-io]` table, using relative paths back to the local workspace. Existing unrelated manifest content is preserved, and the same patches are not inserted a second time. If a conflicting patch already exists, the task stops and asks you to resolve that entry. The patch remains in the checkout so you can enter it and run `cargo test --workspace` manually to investigate a failure. Add `/external/` to the consumer repository's `.gitignore`, as this repository does.

Cargo still checks the downstream dependency's version requirement. If the local workspace version does not satisfy it, update that requirement in the checkout before rerunning external tests. The task checks Cargo's resolved dependency graph and stops if a downstream dependency silently resolves to the registry version instead of the local patch.

### Downstream repositories that depend on each other

When one downstream repository depends on another configured one, name the other's checkout in `patch`, so that both resolve to the checkouts and to this workspace rather than one to the registry:

```toml
[[workspace.metadata.bake.test.external]]
repository = "https://github.com/socketry/downstream-runtime"

[[workspace.metadata.bake.test.external]]
repository = "https://github.com/socketry/downstream-application"
patch = ["downstream-runtime"]
```

The task checks out the named repositories too, and those they name in turn, and patches the repository with all of their crates.io-publishable packages as well as this workspace's. Every name must be the checkout name of another configured repository, named once, and no two of the patched packages may share a name. A repository reached through `patch` is not patched itself unless it is also tested: Cargo applies a workspace's patches only where it is the root, so the tested repository's table covers its whole graph. The table never includes the tested repository's own packages, so if a repository it patches in depends on them from crates.io, the graph holds that registry copy beside the local one. `test:external --name` checks out the repositories the selected one names in `patch` as well, so a repository tested in a job of its own still resolves them, and `test:external:list` lists every configured repository, including those with `coverage = false`.

## Consumer coverage

`test:coverage` shows which code this workspace's tests run. `test:coverage:consumers` shows which of that code the configured downstream repositories', the consumers', tests also run, and so which code only this workspace's own tests reach: interface nothing downstream uses yet, branches only an unusual caller takes, or code no caller needs any more. It reports and does not gate; deciding what to do with each item is a review, not a check.

```sh
cargo bake test:coverage:consumers
cargo bake test:coverage:consumers --jobs 2
cargo bake test:coverage:consumers :: output:json
```

The task checks out and patches the downstream repositories as `test:external` does, calls `test:before`, then runs this workspace's tests under `cargo llvm-cov --workspace --locked --all-targets --all-features` and each consumer's under `cargo llvm-cov --no-rustc-wrapper --dep-coverage <this workspace's packages>`, so that this workspace's code is instrumented wherever a consumer's build contains it, including generic and inline code instantiated in another crate. It requires cargo-llvm-cov 0.7.0 or newer. cargo-llvm-cov warns on every consumer run that `--dep-coverage may not work together with --no-rustc-wrapper`; the combination works, and the warning is only in the consumer's log.

The runs go in parallel, at most `--jobs` at once, by default the number of CPUs; each consumer builds in its own target directory, under `<target>/consumer-coverage/consumers/<name>/target/`, beside its JSON reports and a `cargo.log` of its output. The task sets each consumer's `CARGO_TARGET_DIR` and Cargo build directory, `CARGO_BUILD_BUILD_DIR`, which cargo-llvm-cov supports from 0.6.20, and clears `CARGO_LLVM_COV_TARGET_DIR`, `CARGO_LLVM_COV_BUILD_DIR`, and `LLVM_PROFILE_FILE` for it, since runs sharing a directory remove each other's profiles. Every run is a full instrumented build and test run, and parallel builds each use every CPU, so the default trades memory and disk, about a full target directory for each consumer, for time; downstream test suites that use fixed ports or paths can also collide when they run at once. Use `--jobs 1` to run one at a time. A consumer whose tests reach some of this workspace's code only through a race, such as a drop on another thread, reaches it in some runs and not others, so the counts and items can change between runs of the same commits; compare two runs before reading much into a single item. The first build of each consumer takes as long as building it from scratch, and its target directory is kept for the next run. The directories of repositories no longer measured, removed, renamed, or set to `coverage = false`, are kept too, with their old reports; remove them by hand. A run that fails fails the task, naming its log and repeating its last lines, once every other consumer has finished; a consumer's later runs are skipped after one of its runs fails.

The comparison is by source region, among the files this workspace's own report measures, with `test:coverage`'s rules: regions inside `unreachable!()`, the regions of uninhabited functions, and files in `[[package.metadata.bake.test.coverage.exclude]]` are left out, and a region counts as reached when any instantiation of it runs. The report lists:

- the regions any consumer's build contains that this workspace's tests cover but no consumer's tests reach, by item: a function with its closures and the generic arguments of its type and itself folded in, at its source file and first line, with `all N regions` or the spans of those that are unreached;
- those that consumers' builds contain but no run covers at all, neither this workspace's tests nor a consumer's;
- how many regions consumers reach that this workspace's own tests do not cover;
- the code that no consumer's build contains, such as tests, `#[cfg(test)]` code, and code behind features no consumer enables, as whole files and as items in other files;
- for each consumer, how many regions its build contains and how many its tests reach.

An item keeps its trait's arguments, as in `<Buffer as From<&str>>::from`, since they usually tell distinct impls apart; for a generic impl, such as `PartialEq<[u8; N]>`, the item is named after its shortest instantiation in this workspace's own build, or, for a region only consumers build, in theirs, which for a library macro can be a consumer's function. `:: output:json` gives the same report as data. Documentation tests are not counted, as in `test:coverage`.

Each consumer runs `--workspace --all-targets --all-features` unless its entry sets `arguments`, the Cargo arguments of one run, or a list of them for several runs whose regions are combined; an empty run, `[]` in a list, runs cargo-llvm-cov's own default selection. Arguments after a `--` go to the test binaries, and the task's own flags go before it. The task sets the report options itself and needs every run to test and write a full JSON report, so before a `--` it accepts only the options that select what is built and tested: `--workspace`, `-p`/`--package`, `--exclude`, `--lib`, `--bins`, `--bin`, `--tests`, `--test`, `--examples`, `--example`, `--benches`, `--bench`, `--all-targets`, `-F`/`--features`, `--all-features`, `--no-default-features`, `-r`/`--release`, `--profile`, `--locked`, `--frozen`, `--offline`, and `--exclude-from-test`; `--exclude` and `--exclude-from-test` need `--workspace` in the same run, as cargo-llvm-cov requires, and `--workspace` is accepted only under that name, not as its deprecated alias `--all`. An option's value goes in the next argument or, for a long option, after `=`; either way it must not be empty or start with `-` or `@`, since cargo-llvm-cov 0.9.2 reads an `@file` argument as a file of further arguments. The task refuses any other argument before the `--`, naming it, including cargo-llvm-cov subcommands such as `nextest` or `report` and options that later versions of cargo-llvm-cov add. A test-name filter goes after the `--`, where the test binaries read it. Test-binary options that list the tests, run benchmarks, or run only ignored tests, such as `--list`, `--bench`, or `--ignored`, make the consumer's run reach nothing. A `-p`/`--package` must name a member of the consumer's own workspace by its bare name, or give a pattern: Cargo also tests a package outside the workspace, such as one of this workspace's, one patched in from another checkout, or another dependency, and that package's own tests would count as the consumer's. The task refuses such a run after checking the consumers out and before `test:before`, and refuses a qualified specification, such as `app@0.5`, which can name a non-member that shares a member's name, when it reads the metadata. A pattern matches only workspace members, and Cargo refuses a bare name that matches two packages, so the task lets patterns and members' bare names through; a pattern needs cargo-llvm-cov 0.8.0 or newer, since cargo-llvm-cov 0.7 does not understand package patterns. `--target` is refused too: with `--no-rustc-wrapper`, which the task sets, cargo-llvm-cov builds proc-macros and build scripts without coverage when a target is given, so a consumer whose Cargo configuration sets `build.target` does not measure this workspace's proc-macros either, and the report lists them as not built. Build scripts are not compared at all, since neither run's report includes them. Set `coverage = false` to leave a repository out of the task while `test:external` still tests it; the report names the repositories left out:

```toml
[[workspace.metadata.bake.test.external]]
repository = "https://github.com/socketry/downstream-application"
arguments = [["--workspace", "--all-targets"], ["--package", "client", "--no-default-features"]]

[[workspace.metadata.bake.test.external]]
repository = "https://github.com/socketry/downstream-benchmarks"
coverage = false
```

An item a consumer's tests do not reach may still be used: by a consumer that is not configured, by code a consumer's tests do not run, or by a test that is not a target of the consumer's runs. Treat the list as a set of questions, and check each item before removing or changing it.

## Canonical GitHub workflows

Use this `test.yml` for Socketry Rust repositories. It runs formatting, Clippy, documentation tests, and workspace coverage, checks the publishable packages with the declared minimum Rust version, and checks license headers. The coverage task invokes the optional `test:before` hook and requires 100% coverage of measured source regions. Passing `--all-targets true` includes examples and benchmarks in the coverage run. Do not add a separate `cargo bake test` step to this job; the coverage task runs the tests itself.

Filter both `push` and `pull_request` to `main`. Pull request updates then run through `pull_request`, without a duplicate run from the feature-branch push; merging to `main` still runs the workflow after the merge. Run on `merge_group` too, so that the required `test-result` check reports for each merge queue entry rather than leaving the entry waiting until it times out; the trigger does nothing until the main-branch ruleset has a merge queue. Keep `workflow_dispatch` for manual runs. A workflow with a macOS job also runs on a daily `schedule`, as described after the workflow.

Every step of these workflows has a timeout, so that a step that stalls, such as an install or a download, fails in minutes rather than at its job's timeout, and a re-run handles a transient failure: 5 minutes, or 14 for the coverage run, which takes longer as a project grows. Give each step that a project adds a timeout too: 5 minutes, or 10 where its slowest recent duration leaves too little margin under 5.

The canonical workflow runs on Linux. Add a macOS or Windows job or matrix entry only for code that runs only there, such as a kqueue backend, a platform API, or `cfg(windows)` path handling, and write a comment beside each such entry that says what it covers, for example `# macOS: the kqueue backend runs only there.` When replacing a repository's `test.yml` with this block, keep those entries and their comments, and, for a macOS entry, the macOS form of `test-result` described after the workflow.

```yaml
name: Test

on:
  push:
    branches: [main]
  pull_request:
    branches: [main]
  merge_group:
    types: [checks_requested]
  workflow_dispatch:

permissions:
  contents: read

jobs:
  test:
    runs-on: ubuntu-latest
    timeout-minutes: 20
    steps:
      - uses: actions/checkout@v7
        timeout-minutes: 5
      - uses: actions-rust-lang/setup-rust-toolchain@v2
        timeout-minutes: 5
        with:
          components: clippy, llvm-tools-preview, rustfmt
          # Start new caches: older ones hold `cargo-bake` installed from `bake`, which blocks installing it from `cargo-bake`.
          cache-shared-key: coverage-cargo-bake-v1
      - name: Install Bake launcher
        timeout-minutes: 5
        run: cargo install cargo-bake --locked
      - name: Install coverage tool
        timeout-minutes: 5
        run: cargo install cargo-llvm-cov --locked
      - run: cargo fmt --all -- --check
        timeout-minutes: 5
      - run: cargo clippy --workspace --all-targets --locked -- -D warnings
        timeout-minutes: 5
      - name: Run tests and require complete source-region coverage
        # Coverage instruments every test and takes longer as a project grows, so its slowest run
        # can leave too little margin under 10 minutes.
        timeout-minutes: 14
        run: cargo bake --locked test:coverage --all-targets true

  minimum-rust:
    runs-on: ubuntu-latest
    timeout-minutes: 20
    steps:
      - uses: actions/checkout@v7
        timeout-minutes: 5
      - name: Read the declared minimum Rust version
        timeout-minutes: 5
        id: rust-version
        run: |
          version=$(sed -n 's/^rust-version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
          test -n "$version" || { echo "Cargo.toml declares no rust-version" >&2; exit 1; }
          echo "version=$version" >> "$GITHUB_OUTPUT"
      - uses: dtolnay/rust-toolchain@master
        timeout-minutes: 5
        with:
          toolchain: ${{ steps.rust-version.outputs.version }}
      - name: Build the publishable packages with the declared minimum Rust version
        timeout-minutes: 5
        run: |
          packages=$(cargo metadata --no-deps --format-version 1 --locked | jq -r '.packages[] | select(.publish != []) | "--package=\(.name)"')
          cargo check $packages --all-targets --locked

  license:
    runs-on: ubuntu-latest
    timeout-minutes: 20
    steps:
      - uses: actions/checkout@v7
        timeout-minutes: 5
        with:
          # Copyright lines come from the full history of the commits under review, not of GitHub's merge commit.
          ref: ${{ github.event.pull_request.head.sha || github.sha }}
          fetch-depth: 0
      - uses: actions-rust-lang/setup-rust-toolchain@v2
        timeout-minutes: 5
        with:
          cache-shared-key: license-cargo-bake-v1
      - name: Install Bake launcher
        timeout-minutes: 5
        run: cargo install cargo-bake --locked
      - name: Check license files and Rust source headers
        timeout-minutes: 5
        run: cargo bake --locked license:check

  test-result:
    if: always()
    needs: [test, minimum-rust, license]
    runs-on: ubuntu-latest
    timeout-minutes: 5
    steps:
      - name: Require successful tests and coverage
        timeout-minutes: 5
        env:
          JOB_RESULTS: ${{ toJSON(needs) }}
        run: |
          echo "$JOB_RESULTS" | jq -e 'all(.[]; .result == "success")'
```

The `minimum-rust` job verifies the minimum supported Rust version that the root `Cargo.toml` declares with `rust-version`, in `[package]` or `[workspace.package]`. It checks every publishable package with its tests, examples, and benchmarks, skipping private packages such as the `bake/` task package, which may use newer tools. Every publishable package is checked with that version, so give them the same declaration. Raise the declaration rather than removing the job when a dependency needs a newer version.

The `license` job runs `license:check` from `bake-license`, which `base-project` links into the task package. It fails, naming each file and the fix, when `license:update` would change `license.md`, the README License section, or the license header of any tracked Rust file, including test fixtures such as trybuild compile-fail cases. The Base project release hook runs `license:update`, so this check makes a missing or stale header fail the pull request that introduces it instead of changing sources, and moving the line numbers that compile-fail snapshots record, in a release. To fix a failure, run `cargo bake license:update`, regenerate any compile-fail snapshots whose line numbers moved (for trybuild, `TRYBUILD=overwrite cargo test`), and commit the result. Copyright lines come from the Git history, so the job checks out the pull request's head commit with its full history; the check refuses a shallow clone. A squash merge records one author at the merge date, so a pull request with several authors, merged in a later year, or touching a file changed on `main` since it branched can still leave stale headers; the job's run on the push to `main` reports them, and they are fixed the same way before the next release. A repository whose task package does not link `bake-license` 0.2.9 or later, which provides the task, omits this job.

Require `test-result` alongside the publishing workflow's `check` job in the main-branch ruleset. For a matrix or several required test jobs, list every required job in `needs`. The aggregate runs even when a prerequisite fails, and succeeds only when every listed job succeeds, except for a macOS job that GitHub never gave a runner, as described below. Keep experimental or diagnostic jobs outside that required gate.

GitHub sometimes cancels a macOS job without acquiring a runner when its macOS runners are short of capacity. A workflow with a macOS job replaces the canonical `test-result` with these two jobs, as base-scheduler does, and adds the daily `schedule` trigger, so that such a job does not block merging while anything else still fails, and `main` reports a macOS job that ran and failed. Where the aggregate does not pass at once, any job of the attempt that has not succeeded, including jobs outside `needs`, such as experimental ones, and skipped jobs, fails it, unless it is a macOS job that never got a runner.

```yaml
on:
  # The canonical triggers, and:
  # Daily, so that `main` runs the macOS jobs on days without a merge too; see `macos-on-main`.
  schedule:
    - cron: "37 5 * * *"

jobs:
  # The canonical jobs, with the macOS entries in the `test` matrix, which sets `fail-fast: false`, and:

  # Every job must succeed, except that a macOS job GitHub cancelled without
  # ever giving it a runner does not block: macOS runners are sometimes too
  # scarce to acquire. Such a job reports its matrix as `abandoned`, has no
  # runner and no steps, and carries GitHub's annotation saying so; a macOS job
  # that got a runner and then failed, was cancelled or timed out still fails
  # here, in this attempt or an earlier one of the same run. A new run of the
  # same commit, or a new merge queue entry, starts again from its first
  # attempt; `main` runs the macOS jobs after each merge and daily, and
  # `macos-on-main` reports any that ran and failed.
  test-result:
    if: always()
    # The repository's own required jobs, as in the canonical aggregate.
    needs: [test, minimum-rust, license]
    runs-on: ubuntu-latest
    timeout-minutes: 5
    permissions:
      # The run's jobs, and their annotations, are read only when a job did not succeed.
      actions: read
      checks: read
    steps:
      - name: Require successful tests and coverage
        timeout-minutes: 4
        env:
          JOB_RESULTS: ${{ toJSON(needs) }}
          GH_TOKEN: ${{ github.token }}
          CHECK_RUN_ID: ${{ job.check_run_id }}
        run: |
          set -euo pipefail
          echo "This job's check run: $CHECK_RUN_ID"
          jq -r 'to_entries[] | "\(.key): \(.value.result)"' <<< "$JOB_RESULTS"
          if jq -e 'all(.[]; .result == "success")' <<< "$JOB_RESULTS" > /dev/null; then
            exit 0
          fi
          jq -e 'all(.[]; .result == "success" or .result == "abandoned")' <<< "$JOB_RESULTS" > /dev/null
          # Reads every page, retrying a failed read; after the last attempt, fails.
          read_api() {
            local out
            for attempt in 1 2 3; do
              if out=$(gh api --paginate "$1" --jq "$2"); then
                printf '%s\n' "$out"
                return 0
              fi
              sleep 10
            done
            echo "::error::Could not read $1 from the GitHub API." >&2
            return 1
          }
          # Every job of this attempt but this one that has not succeeded, finished or not. A job waiting on this one, such as `macos-on-main`, is not listed yet.
          failed=$(read_api "repos/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID/attempts/$GITHUB_RUN_ATTEMPT/jobs?per_page=100" \
            '.jobs[] | select(.conclusion != "success")' | jq -s --argjson self "${CHECK_RUN_ID:?has no value}" '[.[] | select(.id != $self)]')
          jq -r '.[] | "\(.name): \(.status) \(.conclusion // ""), runner \(.runner_name // "" | if . == "" then "none" else . end), \(.steps // [] | length) steps"' <<< "$failed"
          # Something did not succeed, and all of it is macOS jobs that GitHub cancelled without a runner.
          jq -e 'length > 0 and all(.[];
            ((.labels // []) | any(ascii_downcase | startswith("macos")))
            and .status == "completed" and .conclusion == "cancelled"
            and (.runner_id // 0) == 0 and (.runner_name // "") == ""
            and (.steps // [] | length) == 0)' <<< "$failed" > /dev/null
          ids=$(jq -r '.[].id' <<< "$failed")
          for id in $ids; do
            messages=$(read_api "repos/$GITHUB_REPOSITORY/check-runs/$id/annotations?per_page=100" '.[].message')
            if ! grep -qx 'The job was not acquired by Runner of type hosted even after multiple attempts' <<< "$messages"; then
              echo "Job $id has no annotation saying that it was not acquired by a runner."
              exit 1
            fi
          done
          # A macOS job that got a runner and did not succeed in an earlier attempt still fails, so that re-running until macOS gets no runner cannot hide it.
          for ((n = 1; n < GITHUB_RUN_ATTEMPT; n++)); do
            earlier=$(read_api "repos/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID/attempts/$n/jobs?per_page=100" \
              '.jobs[] | select(((.labels // []) | any(ascii_downcase | startswith("macos"))) and .conclusion != "success"
                and ((.runner_id // 0) != 0 or (.runner_name // "") != "" or (.steps // [] | length) > 0))
                | "::error::\(.name) got a runner (\(.runner_name // "none")) in attempt \(.run_attempt) and did not succeed: \(.conclusion // "unfinished")."')
            if [ -n "$earlier" ]; then
              echo "$earlier"
              exit 1
            fi
          done
          jq -r '.[] | "::warning::\(.name) never got a runner, so it does not block; main runs it again."' <<< "$failed"

  # On `main`, an issue records a macOS job that ran and failed; one that never
  # got a runner only warns, as in `test-result`. Waiting for `test-result`,
  # whichever way it ends, keeps this job out of the jobs that `test-result`
  # reads, where its skipping on other events would count as a failure.
  # `test` is the job that holds the macOS entries; name that job in `needs`
  # and in `needs.test.result`. The repository needs Issues enabled.
  macos-on-main:
    if: always() && (github.event_name == 'push' || github.event_name == 'schedule') && needs.test.result != 'success'
    needs: [test, test-result]
    runs-on: ubuntu-latest
    timeout-minutes: 5
    # One report at a time, so that two failing runs do not both open the issue, and every waiting report kept in order rather than replaced by the newest.
    concurrency:
      group: ${{ github.workflow }}-macos-on-main
      queue: max
    permissions:
      actions: read
      issues: write
    steps:
      - name: Report macOS jobs that ran and failed
        timeout-minutes: 4
        env:
          GH_TOKEN: ${{ github.token }}
          RUN_URL: ${{ github.server_url }}/${{ github.repository }}/actions/runs/${{ github.run_id }}/attempts/${{ github.run_attempt }}
        run: |
          set -euo pipefail
          read_api() {
            local out
            for attempt in 1 2 3; do
              if out=$(gh api --paginate "$1" --jq "$2"); then
                printf '%s\n' "$out"
                return 0
              fi
              sleep 10
            done
            echo "::error::Could not read $1 from the GitHub API." >&2
            return 1
          }
          macos=$(read_api "repos/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID/attempts/$GITHUB_RUN_ATTEMPT/jobs?per_page=100" \
            '.jobs[] | select(((.labels // []) | any(ascii_downcase | startswith("macos"))) and .conclusion != "success")' | jq -s .)
          # A job ran if it got a runner or has steps.
          ran='def ran: (.runner_id // 0) != 0 or (.runner_name // "") != "" or (.steps // [] | length) > 0;'
          jq -r "$ran"' .[] | select(ran | not) | "::warning::\(.name) never got a runner."' <<< "$macos"
          failed=$(jq -r "$ran"' .[] | select(ran) | "- `\(.name)`: \(.conclusion)"' <<< "$macos")
          if [ -z "$failed" ]; then
            exit 0
          fi
          body=$(printf 'macOS jobs ran and failed on `main` at %s, in %s:\n\n%s\n' "$GITHUB_SHA" "$RUN_URL" "$failed")
          issue=$(read_api "repos/$GITHUB_REPOSITORY/issues?state=open&per_page=100" \
            '.[] | select(.pull_request == null and .title == "macOS fails on main") | .number' | sed -n 1p)
          if [ -n "$issue" ]; then
            gh issue comment "$issue" --repo "$GITHUB_REPOSITORY" --body "$body"
          else
            gh issue create --repo "$GITHUB_REPOSITORY" --title "macOS fails on main" --body "$body"
          fi
          echo "::error::macOS jobs ran and failed on main; see the issue \"macOS fails on main\"."
          exit 1
```

The earlier-attempt check covers only re-runs of the same run: a new push, a re-queued merge queue entry or a new run of the same commit does not see an earlier run's macOS failure, so a real macOS failure can still merge if macOS then gets no runner; the runs on `main` catch it.

A workflow without a macOS job keeps the canonical aggregate.

The standard `test` task remains useful for quick local runs without a coverage report. CI uses `test:coverage` so it enforces the organization-wide source-region coverage requirement.

External compatibility testing is optional. Add `.github/workflows/external.yml` only when the Cargo metadata list contains one or more selected downstream repositories:

Use the same `push` and `pull_request` filters as `test.yml`: pull requests targeting `main` and pushes to `main`. It has no `merge_group` trigger, since it is not a required check. This prevents duplicate downstream test runs for a pull request branch while still checking the merged default branch.

The `list` job writes the checkout names from `test:external:list` to its `names` output, and the `test` job tests each repository in a job of its own, so that each one has its own step timeout and its own result, and the run takes as long as the slowest repository rather than all of them together. `fail-fast: false` lets the other repositories finish when one fails. Without repositories, the `test` job is skipped rather than given an empty matrix, which GitHub Actions rejects.

```yaml
name: External Tests

on:
  push:
    branches: [main]
  pull_request:
    branches: [main]
  workflow_dispatch:

permissions:
  contents: read

jobs:
  list:
    runs-on: ubuntu-latest
    timeout-minutes: 20
    outputs:
      names: ${{ steps.list.outputs.names }}
    steps:
      - uses: actions/checkout@v7
        timeout-minutes: 5
      - uses: actions-rust-lang/setup-rust-toolchain@v2
        timeout-minutes: 5
        with:
          # Start new caches: older ones hold `cargo-bake` installed from `bake`, which blocks installing it from `cargo-bake`.
          cache-shared-key: external-cargo-bake-v1
      - name: Install Bake launcher
        timeout-minutes: 5
        run: cargo install cargo-bake --locked
      - name: List downstream repositories
        id: list
        timeout-minutes: 5
        # The assignment fails the step when the task fails; `echo "names=$(...)"` would hide the failure.
        run: |
          names=$(cargo bake --locked test:external:list)
          echo "names=$names" >> "$GITHUB_OUTPUT"

  test:
    needs: list
    if: needs.list.outputs.names != '[]'
    runs-on: ubuntu-latest
    timeout-minutes: 20
    strategy:
      fail-fast: false
      matrix:
        name: ${{ fromJSON(needs.list.outputs.names) }}
    steps:
      - uses: actions/checkout@v7
        timeout-minutes: 5
      - uses: actions-rust-lang/setup-rust-toolchain@v2
        timeout-minutes: 5
        with:
          cache-shared-key: external-cargo-bake-v1
      - name: Install Bake launcher
        timeout-minutes: 5
        run: cargo install cargo-bake --locked
      - name: Run downstream compatibility tests
        timeout-minutes: 5
        run: cargo bake --locked test:external --name ${{ matrix.name }}

  external-result:
    if: always()
    needs: [list, test]
    runs-on: ubuntu-latest
    timeout-minutes: 5
    steps:
      - name: Require the list and every downstream repository's tests to succeed
        if: always() && (needs.list.result != 'success' || (needs.list.outputs.names != '[]' && needs.test.result != 'success'))
        timeout-minutes: 5
        run: exit 1
```

Require `external-result`, not the `test` jobs, in the main-branch ruleset: the matrix jobs are named after the repositories, so their check names change with the metadata list, and a skipped job counts as passing. The aggregate runs even when a prerequisite fails or the run is cancelled. Its one step fails, and with it the job, unless `list` succeeded and either found no repositories or every `test` job succeeded, so a `test` job skipped for any other reason, such as a cancelled run, fails it too. Checkout names contain only letters, numbers, dots, underscores, and hyphens, and do not start with a hyphen, so they are safe in the JSON output and on the command line.

Each `test` job checks out, patches, and tests one repository, so its test step has the default 5-minute timeout. A repository with `patch` also checks out and builds the repositories it patches in, which is one reason to raise it. Raise it to 10 if the slowest repository's recent duration leaves too little margin under 5.

The external task creates fresh checkouts in the workflow's temporary runner and applies the local patches before testing. Remove this workflow, and `external-result` from the ruleset, when the metadata list becomes empty.
