// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

use super::{ConsumerCoverage, ConsumerReach, Regions, compare, item_name, read};
use crate::exclusions::Exclusion;
use crate::test_support::TemporaryDirectory;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

const LIBRARY: &str = "pub fn used() {
    first();
    second();
}

pub fn unused() {
    third();
}

pub fn never() {
    unreachable!(\"never\");
}

pub fn generic() {
    fourth();
}

#[cfg(test)]
fn own_only() {
    fifth();
}

pub enum Never {}

impl Never {
    pub fn stream(self) -> u32 {
        match self {}
    }
}
";

const TEST_ONLY: &str = "fn helper() {
    sixth();
}
";

/// A workspace root holding the fixture's source files, canonical, as reports' paths are.
struct Fixture {
    _directory: TemporaryDirectory,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let directory = TemporaryDirectory::new();
        let root = fs::canonicalize(directory.path()).expect("canonical fixture root");
        fs::create_dir_all(root.join("src")).expect("create the fixture's src");
        fs::write(root.join("src/lib.rs"), LIBRARY).expect("write lib.rs");
        fs::write(root.join("src/test_only.rs"), TEST_ONLY).expect("write test_only.rs");
        fs::write(root.join("src/excluded.rs"), TEST_ONLY).expect("write excluded.rs");
        Self {
            _directory: directory,
            root,
        }
    }

    fn path(&self, file: &str) -> PathBuf {
        self.root.join(file)
    }

    /// Write a report and read it back, accepting the files under the root.
    fn read(&self, name: &str, report: &Value) -> Regions {
        let path = self.root.join(name);
        fs::write(&path, report.to_string()).expect("write the report");
        let root = self.root.clone();
        read(&path, &self.root, &move |path: &Path| {
            path.starts_with(&root)
        })
        .expect("a valid report")
    }
}

/// The region spanning `needle`'s text in `source`, as `[start line, start column, end line, end column, count, file 0, 0, kind 0]`.
fn region(source: &str, needle: &str, count: u64) -> Value {
    let start = source
        .find(needle)
        .expect("source contains the region's text");
    let (start_line, start_column) = position(source, start);
    let (end_line, end_column) = position(source, start + needle.len());
    json!([
        start_line,
        start_column,
        end_line,
        end_column,
        count,
        0,
        0,
        0
    ])
}

fn position(source: &str, offset: usize) -> (usize, usize) {
    let prefix = &source[..offset];
    let line = prefix.matches('\n').count() + 1;
    let column = offset - prefix.rfind('\n').map_or(0, |index| index + 1) + 1;
    (line, column)
}

fn function(name: &str, filename: impl Into<Value>, regions: Vec<Value>) -> Value {
    json!({"name": name, "filenames": [filename.into()], "regions": regions})
}

fn export(files: &[PathBuf], functions: Vec<Value>) -> Value {
    let files: Vec<_> = files.iter().map(|path| json!({"filename": path})).collect();
    json!({"data": [{"files": files, "functions": functions}], "type": "llvm.coverage.json.export"})
}

const USED_BODY: &str = "{\n    first();\n    second();\n}";
const UNUSED_BODY: &str = "{\n    third();\n}";
const GENERIC_BODY: &str = "{\n    fourth();\n}";

fn workspace_report(fixture: &Fixture) -> Value {
    let lib = fixture.path("src/lib.rs");
    let mut kind_two = region(LIBRARY, "first();", 0);
    kind_two[7] = json!(2);
    export(
        &[
            lib.clone(),
            fixture.path("src/test_only.rs"),
            fixture.path("src/excluded.rs"),
        ],
        vec![
            function(
                "_ZN7fixture4used17h0123456789abcdefE",
                &*lib.to_string_lossy(),
                vec![
                    region(LIBRARY, USED_BODY, 1),
                    region(LIBRARY, "first();", 1),
                    region(LIBRARY, "second();", 0),
                    kind_two,
                ],
            ),
            function(
                "fixture::unused",
                "src/lib.rs",
                vec![
                    region(LIBRARY, UNUSED_BODY, 1),
                    region(LIBRARY, "third();", 1),
                ],
            ),
            function(
                "fixture::never",
                &*lib.to_string_lossy(),
                vec![region(LIBRARY, "unreachable!(\"never\")", 0)],
            ),
            function(
                "<fixture::Never>::stream",
                &*lib.to_string_lossy(),
                vec![region(LIBRARY, "pub fn stream(self) -> u32", 0)],
            ),
            function(
                "fixture::generic::<u8>",
                &*lib.to_string_lossy(),
                vec![
                    region(LIBRARY, GENERIC_BODY, 0),
                    region(LIBRARY, "fourth();", 0),
                ],
            ),
            function(
                "fixture::own_only",
                &*lib.to_string_lossy(),
                vec![region(LIBRARY, "{\n    fifth();\n}", 1)],
            ),
            function(
                "fixture::helper",
                &*fixture.path("src/test_only.rs").to_string_lossy(),
                vec![region(TEST_ONLY, "sixth();", 1)],
            ),
            function(
                "fixture::excluded",
                &*fixture.path("src/excluded.rs").to_string_lossy(),
                vec![region(TEST_ONLY, "sixth();", 1)],
            ),
        ],
    )
}

fn consumer_reports(fixture: &Fixture) -> (Value, Value) {
    let lib = fixture.path("src/lib.rs");
    let lib = &*lib.to_string_lossy();
    let alpha = export(
        &[],
        vec![
            function(
                "fixture::used::{closure#0}",
                lib,
                vec![
                    region(LIBRARY, USED_BODY, 1),
                    region(LIBRARY, "first();", 1),
                    region(LIBRARY, "second();", 0),
                ],
            ),
            function(
                "fixture::a_longer_alias_of_used",
                lib,
                vec![region(LIBRARY, "first();", 0)],
            ),
            function(
                "fixture::unused",
                lib,
                vec![
                    region(LIBRARY, UNUSED_BODY, 0),
                    region(LIBRARY, "third();", 0),
                ],
            ),
            function(
                "fixture::never",
                lib,
                vec![region(LIBRARY, "unreachable!(\"never\")", 0)],
            ),
            function(
                "<fixture::Never>::stream",
                lib,
                vec![region(LIBRARY, "pub fn stream(self) -> u32", 0)],
            ),
            // Outside the workspace, and so not read.
            function(
                "dependency::function",
                "/elsewhere/src/lib.rs",
                vec![json!([1, 1, 1, 2, 1, 0, 0, 0])],
            ),
            // In the workspace, but in no file the workspace's own report measures.
            function(
                "fixture::excluded",
                &*fixture.path("src/excluded.rs").to_string_lossy(),
                vec![region(TEST_ONLY, "sixth();", 1)],
            ),
        ],
    );
    let beta = export(
        &[],
        vec![
            function(
                "fixture::used",
                lib,
                vec![
                    region(LIBRARY, USED_BODY, 0),
                    region(LIBRARY, "second();", 1),
                ],
            ),
            function(
                "fixture::generic::<u16>",
                lib,
                vec![
                    region(LIBRARY, GENERIC_BODY, 0),
                    region(LIBRARY, "fourth();", 1),
                ],
            ),
        ],
    );
    (alpha, beta)
}

fn comparison(fixture: &Fixture) -> ConsumerCoverage {
    let workspace = fixture.read("workspace.json", &workspace_report(fixture));
    let (alpha, beta) = consumer_reports(fixture);
    let consumers = vec![
        ("alpha".to_owned(), fixture.read("alpha.json", &alpha)),
        ("beta".to_owned(), fixture.read("beta.json", &beta)),
    ];
    let exclusions = [Exclusion {
        path: fixture.path("src/excluded.rs"),
        display: "src/excluded.rs".to_owned(),
        reason: "fixture".to_owned(),
    }];
    compare(
        &fixture.root,
        workspace,
        consumers,
        &exclusions,
        Path::new("/reports"),
    )
    .expect("a valid comparison")
}

#[test]
fn names_items_without_hashes_generic_arguments_or_closures() {
    let cases = [
        ("_ZN7fixture4used17h0123456789abcdefE", "fixture::used"),
        ("fixture::Pool<T>::take::<u8>", "fixture::Pool::take"),
        (
            "<fixture::Block<u8> as core::ops::drop::Drop>::drop",
            "<fixture::Block as core::ops::drop::Drop>::drop",
        ),
        ("fixture::map::<fn() -> u8>::{closure#0}", "fixture::map"),
        (
            "fixture::run::{closure#0}::{closure#1}::inner",
            "fixture::run::inner",
        ),
        ("fixture::broken::{closure#0", "fixture::broken"),
        ("fixture as other", "fixture as other"),
        (
            "_RINvNtCseDZgyRCyxXC_11base_buffer7storage10drop_ownerKb1_ECs3lM2cwtZDON_11allocations",
            "base_buffer::storage::drop_owner",
        ),
        (
            "_RNCNvCs3lM2cwtZDON_11allocationss_47headers_before_shared_payloads_allocate_nothing0B3_",
            "allocations::headers_before_shared_payloads_allocate_nothing",
        ),
        (
            "_RNvMs0_NtCseDZgyRCyxXC_11base_buffer11buffer_listNtB5_10BufferList11drop_shared",
            "<base_buffer::buffer_list::BufferList>::drop_shared",
        ),
        (
            "_RNvXININtCseDZgyRCyxXC_11base_buffer8provider0pERpNtB5_8Provider11reservationB7_",
            "<&_ as base_buffer::provider::Provider>::reservation",
        ),
        (
            "_ZN7fixture3run28_$u7b$$u7b$closure$u7d$$u7d$17h0123456789abcdefE",
            "fixture::run",
        ),
        ("fixture::Vec<Vec<u8>>::len", "fixture::Vec::len"),
        (
            "<fixture::Layer<&fixture::Layer<u8>> as fixture::Provider>::allocate",
            "<fixture::Layer as fixture::Provider>::allocate",
        ),
        (
            "<fixture::Shared as core::convert::From<alloc::vec::Vec<u8>>>::from::<u8>",
            "<fixture::Shared as core::convert::From<alloc::vec::Vec<u8>>>::from",
        ),
        (
            "<&[u8] as core::cmp::PartialEq<fixture::Shared>>::eq",
            "<&[u8] as core::cmp::PartialEq<fixture::Shared>>::eq",
        ),
        (
            "<<fixture::A<u8> as fixture::B<fn() -> u8>>::C as fixture::D>::f",
            "<<fixture::A as fixture::B<fn() -> u8>>::C as fixture::D>::f",
        ),
    ];
    for (symbol, expected) in cases {
        assert_eq!(item_name(symbol), expected, "{symbol}");
    }
}

#[test]
fn compares_workspace_and_consumer_regions() {
    let fixture = Fixture::new();
    let coverage = comparison(&fixture);
    let json = serde_json::to_value(&coverage).expect("the comparison serializes");

    // `used`'s three regions, `unused`'s two and `generic`'s two.
    assert_eq!(json["library_regions"], 7);
    assert_eq!(json["covered_regions"], 4);
    assert_eq!(json["reached_regions"], 4);
    assert_eq!(json["reached_only_by_consumers"], 2);
    assert_eq!(
        json["consumers"],
        json!([
            {"name": "alpha", "built_regions": 5, "reached_regions": 2},
            {"name": "beta", "built_regions": 4, "reached_regions": 2},
        ])
    );
    assert_eq!(
        json["unreached"],
        json!([{
            "path": "src/lib.rs",
            "line": 6,
            "item": "fixture::unused",
            "regions": 2,
            "spans": [
                {"start": [6, 17], "end": [8, 2]},
                {"start": [7, 5], "end": [7, 13]},
            ],
        }])
    );
    assert_eq!(
        json["uncovered"],
        json!([{
            "path": "src/lib.rs",
            "line": 14,
            "item": "fixture::generic",
            "regions": 2,
            "spans": [{"start": [14, 18], "end": [16, 2]}],
        }])
    );
    assert_eq!(
        json["not_built"],
        json!({
            "regions": 2,
            "files": [{"path": "src/test_only.rs", "regions": 1}],
            "items": [{
                "path": "src/lib.rs",
                "line": 19,
                "item": "fixture::own_only",
                "regions": 1,
                "spans": [{"start": [19, 15], "end": [21, 2]}],
            }],
        })
    );
    assert_eq!(json["reports"], "/reports");
}

#[test]
fn displays_the_comparison() {
    let fixture = Fixture::new();
    assert_eq!(
        comparison(&fixture).to_string(),
        "Consumer coverage of 7 source regions that consumers' builds contain: this workspace's tests cover 4, and consumers' tests reach 4.
  alpha: reaches 2 of the 5 regions its build contains
  beta: reaches 2 of the 4 regions its build contains
Covered by this workspace's tests but reached by no consumer: 2 regions in 1 item.
  src/lib.rs:6 fixture::unused: all 2 regions
Covered by no run: 1 region in 1 item.
  src/lib.rs:14 fixture::generic: 1 of 2 regions, at 14:18-16:2
Reached by consumers but not covered by this workspace's tests: 2 regions.
Not built by any consumer: 2 regions, in 1 file no consumer's build contains and 1 item.
  src/test_only.rs: 1 region
  src/lib.rs:19 fixture::own_only: its 1 region
Reports and logs are in /reports."
    );
    assert_eq!(
        ConsumerCoverage {
            consumers: vec![ConsumerReach {
                name: "unrelated".to_owned(),
                built_regions: 0,
                reached_regions: 0,
            }],
            ..ConsumerCoverage::default()
        }
        .to_string(),
        "Consumer coverage of 0 source regions that consumers' builds contain: this workspace's tests cover 0, and consumers' tests reach 0.
  unrelated: its build contains none of this workspace's measured code; check that it depends on this workspace's packages
Covered by this workspace's tests but reached by no consumer: 0 regions in 0 items.
Covered by no run: 0 regions in 0 items.
Reached by consumers but not covered by this workspace's tests: 0 regions.
Not built by any consumer: 0 regions, in 0 files no consumer's build contains and 0 items."
    );
    assert_eq!(
        ConsumerCoverage::default().to_string(),
        "No downstream repositories are configured for consumer coverage"
    );
}

#[test]
fn merges_runs_counting_a_region_covered_by_any_run() {
    let fixture = Fixture::new();
    let lib = fixture.path("src/lib.rs");
    let lib = &*lib.to_string_lossy();
    let mut regions = fixture.read(
        "first.json",
        &export(
            &[fixture.path("src/lib.rs")],
            vec![function(
                "fixture::used",
                lib,
                vec![region(LIBRARY, "first();", 0)],
            )],
        ),
    );
    regions.merge(fixture.read(
        "second.json",
        &export(
            &[fixture.path("src/test_only.rs")],
            vec![
                function("fixture::used", lib, vec![region(LIBRARY, "first();", 1)]),
                function("fixture::alias", lib, vec![region(LIBRARY, "first();", 0)]),
            ],
        ),
    ));
    assert_eq!(regions.files.len(), 2);
    let [state] = &regions.regions.values().collect::<Vec<_>>()[..] else {
        unreachable!("both runs report the same region");
    };
    assert!(state.covered);
    assert_eq!(
        state.items.iter().collect::<Vec<_>>(),
        ["fixture::alias", "fixture::used"]
    );
}

#[test]
fn reads_regions_with_extra_fields() {
    let fixture = Fixture::new();
    let mut extended = region(LIBRARY, "first();", 1);
    extended
        .as_array_mut()
        .expect("a region array")
        .push(json!(7));
    let regions = fixture.read(
        "extended.json",
        &export(
            &[],
            vec![function("fixture::used", "src/lib.rs", vec![extended])],
        ),
    );
    assert_eq!(regions.regions.len(), 1);
}

#[test]
fn rejects_unreadable_and_invalid_reports() {
    let fixture = Fixture::new();
    let include = |_: &Path| true;
    let read_report = |name: &str, report: Option<Value>| {
        let path = fixture.root.join(name);
        if let Some(report) = report {
            fs::write(&path, report.to_string()).expect("write the report");
        }
        read(&path, &fixture.root, &include)
            .expect_err("the report should fail")
            .to_string()
    };

    assert!(read_report("missing.json", None).contains("failed to read coverage report"));
    assert!(
        read_report("invalid.json", Some(json!({"data": 1})))
            .contains("invalid cargo-llvm-cov JSON report")
    );
    assert!(
        read_report(
            "short.json",
            Some(export(
                &[],
                vec![function("f", "src/lib.rs", vec![json!([1, 1, 1, 2])])]
            ))
        )
        .contains("a coverage region of at least eight numbers")
    );
    assert!(
        read_report(
            "string.json",
            Some(export(
                &[],
                vec![function(
                    "f",
                    "src/lib.rs",
                    vec![json!(["1", 1, 1, 2, 1, 0, 0, 0])]
                )]
            ))
        )
        .contains("invalid cargo-llvm-cov JSON report")
    );
    let truncated = fixture.root.join("truncated.json");
    fs::write(
        &truncated,
        r#"{"data": [{"files": [], "functions": [{"name": "f", "filenames": ["src/lib.rs"], "regions": [[1, 1, 1, 2, 1, 0, 0, 0, "#,
    )
    .expect("write a truncated report");
    assert!(
        read(&truncated, &fixture.root, &include)
            .expect_err("a truncated report should fail")
            .to_string()
            .contains("EOF while parsing")
    );
    assert!(
        read_report(
            "index.json",
            Some(export(
                &[],
                vec![function(
                    "f",
                    "src/lib.rs",
                    vec![json!([1, 1, 1, 2, 1, 3, 0, 0])]
                )]
            ))
        )
        .contains("has a region with an invalid file index")
    );
}

#[test]
fn rejects_comparisons_it_cannot_make() {
    let fixture = Fixture::new();
    let compare_with = |workspace: Regions| {
        compare(
            &fixture.root,
            workspace,
            Vec::new(),
            &[],
            Path::new("/reports"),
        )
        .expect_err("the comparison should fail")
        .to_string()
    };

    assert!(compare_with(Regions::default()).contains("contains no source files"));

    let lib = fixture.path("src/lib.rs");
    let past_the_end = fixture.read(
        "past.json",
        &export(
            std::slice::from_ref(&lib),
            vec![function(
                "f",
                &*lib.to_string_lossy(),
                vec![json!([1, 1, 1, 400, 1, 0, 0, 0])],
            )],
        ),
    );
    assert!(compare_with(past_the_end).contains("column exceeds its source line"));

    let workspace = fixture.read("workspace.json", &workspace_report(&fixture));
    let consumer = fixture.read(
        "consumer.json",
        &export(
            &[],
            vec![function(
                "f",
                &*lib.to_string_lossy(),
                vec![json!([2, 1, 2, 400, 1, 0, 0, 0])],
            )],
        ),
    );
    assert!(
        compare(
            &fixture.root,
            workspace,
            vec![("alpha".to_owned(), consumer)],
            &[],
            Path::new("/reports")
        )
        .expect_err("a consumer's invalid region should fail")
        .to_string()
        .contains("column exceeds its source line")
    );

    let removed = fixture.path("src/removed.rs");
    fs::write(&removed, TEST_ONLY).expect("write removed.rs");
    let regions = fixture.read(
        "removed.json",
        &export(
            std::slice::from_ref(&removed),
            vec![function(
                "f",
                &*removed.to_string_lossy(),
                vec![region(TEST_ONLY, "sixth();", 1)],
            )],
        ),
    );
    fs::remove_file(&removed).expect("remove removed.rs");
    assert!(compare_with(regions).contains("failed to read covered source file"));
}

#[test]
fn sorts_items_by_path_and_line() {
    let fixture = Fixture::new();
    let lib = fixture.path("src/lib.rs");
    let lib = &*lib.to_string_lossy();
    let functions = |count| {
        vec![
            function(
                "fixture::generic",
                lib,
                vec![region(LIBRARY, GENERIC_BODY, count)],
            ),
            function(
                "fixture::unused",
                lib,
                vec![region(LIBRARY, UNUSED_BODY, count)],
            ),
            function(
                "fixture::used",
                lib,
                vec![region(LIBRARY, USED_BODY, count)],
            ),
        ]
    };
    let workspace = fixture.read(
        "workspace.json",
        &export(&[fixture.path("src/lib.rs")], functions(1)),
    );
    let consumer = fixture.read("consumer.json", &export(&[], functions(0)));
    let coverage = compare(
        &fixture.root,
        workspace,
        vec![("alpha".to_owned(), consumer)],
        &[],
        Path::new("/reports"),
    )
    .expect("a valid comparison");
    let items: Vec<_> = coverage
        .unreached
        .iter()
        .map(|item| (item.line, item.item.as_str()))
        .collect();
    assert_eq!(
        items,
        [
            (1, "fixture::used"),
            (6, "fixture::unused"),
            (14, "fixture::generic")
        ]
    );
}

#[test]
fn names_items_after_this_workspace_where_its_build_holds_the_region() {
    let fixture = Fixture::new();
    let lib = fixture.path("src/lib.rs");
    let lib = &*lib.to_string_lossy();
    let workspace = fixture.read(
        "workspace.json",
        &export(
            &[fixture.path("src/lib.rs")],
            vec![function(
                "fixture::unused_with_a_long_name",
                lib,
                vec![region(LIBRARY, UNUSED_BODY, 1)],
            )],
        ),
    );
    // A consumer's function holds both regions, as when it expands a library macro; only the second is outside this workspace's build.
    let consumer = fixture.read(
        "consumer.json",
        &export(
            &[],
            vec![
                function(
                    "app::run",
                    lib,
                    vec![
                        region(LIBRARY, UNUSED_BODY, 0),
                        region(LIBRARY, GENERIC_BODY, 0),
                    ],
                ),
                function("app::ran", lib, vec![region(LIBRARY, GENERIC_BODY, 0)]),
            ],
        ),
    );
    let coverage = compare(
        &fixture.root,
        workspace,
        vec![("app".to_owned(), consumer)],
        &[],
        Path::new("/reports"),
    )
    .expect("a valid comparison");
    assert_eq!(
        coverage.unreached[0].item,
        "fixture::unused_with_a_long_name"
    );
    // Among names of one length, the first in order.
    assert_eq!(coverage.uncovered[0].item, "app::ran");
}
