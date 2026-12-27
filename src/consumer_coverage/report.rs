// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

//! Reading `cargo llvm-cov` JSON reports into regions, and comparing this workspace's own regions with its consumers'.

use bake::{Error, Result};
use serde::de::{self, Deserializer, IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::coverage::{Position, SourceFile, SourceRegion, compare_regions, resolve_source_path};
use crate::exclusions::Exclusion;

/// An `llvm-cov export` JSON report, as `cargo llvm-cov --json` writes it, with the fields compared here.
#[derive(Deserialize)]
struct Export {
    data: Vec<ExportData>,
}

#[derive(Deserialize)]
struct ExportData {
    files: Vec<ExportFile>,
    functions: Vec<ExportFunction>,
}

#[derive(Deserialize)]
struct ExportFile {
    filename: String,
}

#[derive(Deserialize)]
struct ExportFunction {
    name: String,
    filenames: Vec<String>,
    regions: Vec<ExportRegion>,
}

/// A region's first eight fields: start line and column, end line and column, execution count, file index, expanded file index, and kind. Later fields, if any, are ignored.
struct ExportRegion([u64; 8]);

impl<'de> Deserialize<'de> for ExportRegion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        deserializer.deserialize_seq(ExportRegionVisitor)
    }
}

struct ExportRegionVisitor;

impl<'de> Visitor<'de> for ExportRegionVisitor {
    type Value = ExportRegion;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a coverage region of at least eight numbers")
    }

    fn visit_seq<A: SeqAccess<'de>>(
        self,
        mut sequence: A,
    ) -> std::result::Result<ExportRegion, A::Error> {
        let mut fields = [0; 8];
        for (index, field) in fields.iter_mut().enumerate() {
            *field = sequence
                .next_element()?
                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
        }
        while sequence.next_element::<IgnoredAny>()?.is_some() {}
        Ok(ExportRegion(fields))
    }
}

/// What the runs of one workspace report about this workspace's source regions.
#[derive(Debug, Default)]
pub(crate) struct Regions {
    /// The source files the reports list. A consumer's report, made with `--dep-coverage`, lists none, so the comparison measures the files this workspace's own report lists.
    files: HashSet<PathBuf>,
    regions: HashMap<SourceRegion, RegionState>,
}

#[derive(Debug, Default)]
struct RegionState {
    covered: bool,
    /// The items, functions with their generic arguments and closures dropped, whose records hold the region.
    items: BTreeSet<String>,
}

impl Regions {
    /// Add another run's regions: a region is covered when any run covers it.
    pub(crate) fn merge(&mut self, other: Regions) {
        self.files.extend(other.files);
        for (region, state) in other.regions {
            let entry = self.regions.entry(region).or_default();
            entry.covered |= state.covered;
            entry.items.extend(state.items);
        }
    }
}

/// Read the code and expansion regions of a report whose source files `include` accepts, resolving relative file names against `directory`, where Cargo ran.
///
/// A region is covered when any function record holding it, any instantiation, has a nonzero count, as `test:coverage` counts it.
pub(crate) fn read(
    path: &Path,
    directory: &Path,
    include: &(dyn Fn(&Path) -> bool + Sync),
) -> Result<Regions> {
    let bytes = fs::read(path).map_err(|error| {
        Error::new(format!(
            "failed to read coverage report {}: {error}",
            path.display()
        ))
    })?;
    let export: Export = serde_json::from_slice(&bytes).map_err(|error| {
        Error::new(format!(
            "invalid cargo-llvm-cov JSON report {}: {error}",
            path.display()
        ))
    })?;

    // Each report names the same few files in many function records.
    let mut paths: HashMap<String, Option<PathBuf>> = HashMap::new();
    let mut resolve = |filename: &str| {
        paths
            .entry(filename.to_owned())
            .or_insert_with(|| {
                let path = resolve_source_path(Path::new(filename), directory);
                include(&path).then_some(path)
            })
            .clone()
    };

    let mut regions = Regions::default();
    for data in export.data {
        regions
            .files
            .extend(data.files.iter().filter_map(|file| resolve(&file.filename)));
        for function in data.functions {
            let mut item = None;
            for ExportRegion(
                [
                    start_line,
                    start_column,
                    end_line,
                    end_column,
                    count,
                    file,
                    _,
                    kind,
                ],
            ) in function.regions
            {
                if kind > 1 {
                    continue;
                }
                let filename = usize::try_from(file)
                    .ok()
                    .and_then(|file| function.filenames.get(file))
                    .ok_or_else(|| {
                        Error::new(format!(
                            "coverage report {} has a region with an invalid file index",
                            path.display()
                        ))
                    })?;
                let Some(path) = resolve(filename) else {
                    continue;
                };
                let region = SourceRegion {
                    path,
                    start: position(start_line, start_column),
                    end: position(end_line, end_column),
                    kind: kind as usize,
                };
                let state = regions.regions.entry(region).or_default();
                state.covered |= count > 0;
                state.items.insert(
                    item.get_or_insert_with(|| item_name(&function.name))
                        .clone(),
                );
            }
        }
    }
    Ok(regions)
}

fn position(line: u64, column: u64) -> Position {
    Position {
        line: usize::try_from(line).unwrap_or(usize::MAX),
        column: usize::try_from(column).unwrap_or(usize::MAX),
    }
}

/// A function's readable path: its symbol demangled, without its hash, closures, or the generic arguments of its type or itself, so that a generic function's instantiations and its closures count as one item. A trait's arguments, as in `<T as From<&str>>::from`, stay: they usually tell distinct impls apart.
pub(crate) fn item_name(symbol: &str) -> String {
    let demangled = format!("{:#}", rustc_demangle::demangle(symbol));
    let mut name = String::with_capacity(demangled.len());
    // For each open qualified path, as in `<T as Trait>::f`, whether its trait has begun.
    let mut qualified: Vec<bool> = Vec::new();
    // The depth of the generic arguments being dropped, and of those being kept.
    let mut dropping = 0usize;
    let mut keeping = 0usize;
    let mut previous = ' ';
    for character in demangled.chars() {
        // The arrow of a function type, as in `fn() -> T`, closes nothing.
        let closing = character == '>' && previous != '-';
        let generic =
            character == '<' && (previous == ':' || previous == '_' || previous.is_alphanumeric());
        previous = character;
        if dropping > 0 {
            dropping = dropping + usize::from(character == '<') - usize::from(closing);
            continue;
        }
        if keeping > 0 {
            keeping = keeping + usize::from(character == '<') - usize::from(closing);
        } else if generic && qualified.last() == Some(&true) {
            keeping = 1;
        } else if generic {
            dropping = 1;
            if name.ends_with("::") {
                name.truncate(name.len() - 2);
            }
            continue;
        } else if character == '<' {
            qualified.push(false);
        } else if closing {
            qualified.pop();
        }
        name.push(character);
        if keeping == 0
            && name.ends_with(" as ")
            && let Some(trait_begun) = qualified.last_mut()
        {
            *trait_begun = true;
        }
    }
    // `-C instrument-coverage` makes rustc use v0 symbols, which name a closure `{closure#N}`; legacy symbols' `{{closure}}` is folded too, as a fallback.
    name = name.replace("::{{closure}}", "");
    while let Some(start) = name.find("::{closure#") {
        let end = name[start..]
            .find('}')
            .map_or(name.len(), |offset| start + offset + 1);
        name.replace_range(start..end, "");
    }
    name
}

/// The comparison of this workspace's own coverage with its consumers'. Its text form is the report people read; `output:json` gives it as data.
#[derive(Debug, Default, Serialize)]
pub(crate) struct ConsumerCoverage {
    /// The regions of this workspace's measured files that at least one consumer's build contains.
    pub library_regions: usize,
    /// How many of them this workspace's own tests cover.
    pub covered_regions: usize,
    /// How many of them at least one consumer's tests reach.
    pub reached_regions: usize,
    /// How many of them consumers reach but this workspace's own tests do not cover.
    pub reached_only_by_consumers: usize,
    pub consumers: Vec<ConsumerReach>,
    /// Items with regions this workspace's tests cover but no consumer's tests reach.
    pub unreached: Vec<ItemRegions>,
    /// Items with regions that consumers' builds contain but no run covers.
    pub uncovered: Vec<ItemRegions>,
    pub not_built: NotBuilt,
    /// The directory holding every run's log and JSON report, when anything ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reports: Option<PathBuf>,
    /// The configured downstream repositories that set `coverage = false`, and so were not measured.
    pub left_out: Vec<String>,
}

/// One consumer's share of the library regions.
#[derive(Debug, Serialize)]
pub(crate) struct ConsumerReach {
    pub name: String,
    /// The library regions its build contains.
    pub built_regions: usize,
    /// How many of them its tests reach.
    pub reached_regions: usize,
}

/// Regions of this workspace's own build that no consumer's build contains, such as tests, `#[cfg(test)]` code, and code behind features no consumer enables.
#[derive(Debug, Default, Serialize)]
pub(crate) struct NotBuilt {
    pub regions: usize,
    /// Files no consumer build contains a region of.
    pub files: Vec<FileRegions>,
    /// Items in the other files.
    pub items: Vec<ItemRegions>,
}

#[derive(Debug, Serialize)]
pub(crate) struct FileRegions {
    pub path: PathBuf,
    pub regions: usize,
}

/// Some of an item's regions, by source span.
#[derive(Debug, Serialize)]
pub(crate) struct ItemRegions {
    /// The source file, relative to the workspace root.
    pub path: PathBuf,
    /// The line of the item's first region.
    pub line: usize,
    pub item: String,
    /// The item's regions that the category counts from: the regions consumers' builds contain, or for code no consumer builds, the regions of this workspace's own build.
    pub regions: usize,
    /// The regions in the category, as `[line, column]` start and end positions.
    pub spans: Vec<Span>,
}

#[derive(Debug, Serialize)]
pub(crate) struct Span {
    pub start: [usize; 2],
    pub end: [usize; 2],
}

/// The regions of one item, in the categories each region falls in.
#[derive(Default)]
struct Tally<'a> {
    first: Option<Position>,
    library: usize,
    own: usize,
    unreached: Vec<&'a SourceRegion>,
    uncovered: Vec<&'a SourceRegion>,
    not_built: Vec<&'a SourceRegion>,
}

/// Compare this workspace's own regions with each consumer's, among the files the workspace's own report measures, leaving out excluded files, regions inside `unreachable!()`, and uninhabited functions.
pub(crate) fn compare(
    root: &Path,
    workspace: Regions,
    consumers: Vec<(String, Regions)>,
    exclusions: &[Exclusion],
    reports: &Path,
) -> Result<ConsumerCoverage> {
    let measured: HashSet<PathBuf> = workspace
        .files
        .iter()
        .filter(|path| !exclusions.iter().any(|exclusion| exclusion.path == **path))
        .cloned()
        .collect();
    if workspace.files.is_empty() {
        return Err(Error::new(
            "this workspace's cargo-llvm-cov JSON report contains no source files",
        ));
    }
    let mut sources = HashMap::new();
    let own = retain(workspace.regions, &measured, &mut sources)?;
    let consumers = consumers
        .into_iter()
        .map(|(name, regions)| Ok((name, retain(regions.regions, &measured, &mut sources)?)))
        .collect::<Result<Vec<_>>>()?;

    let mut library: HashMap<&SourceRegion, bool> = HashMap::new();
    for (_, regions) in &consumers {
        for (region, state) in regions {
            *library.entry(region).or_default() |= state.covered;
        }
    }
    let library_files: HashSet<&Path> =
        library.keys().map(|region| region.path.as_path()).collect();

    // This workspace's own names come first: a region of a library macro that a consumer expands sits in the library's source, inside the consumer's function.
    let item = |region: &SourceRegion| {
        let names: Vec<&String> = match own.get(region) {
            Some(state) => state.items.iter().collect(),
            None => consumers
                .iter()
                .filter_map(|(_, regions)| regions.get(region))
                .flat_map(|state| &state.items)
                .collect(),
        };
        names
            .into_iter()
            .min_by(|left, right| left.len().cmp(&right.len()).then_with(|| left.cmp(right)))
            .cloned()
            .unwrap_or_default()
    };

    let mut coverage = ConsumerCoverage {
        library_regions: library.len(),
        reports: Some(reports.to_owned()),
        ..ConsumerCoverage::default()
    };
    let mut tallies: BTreeMap<(&Path, String), Tally> = BTreeMap::new();
    let mut not_built_files: BTreeMap<&Path, usize> = BTreeMap::new();
    for region in own.keys().chain(
        library
            .keys()
            .copied()
            .filter(|region| !own.contains_key(*region)),
    ) {
        let covered = own.get(region).is_some_and(|state| state.covered);
        let reached = library.get(region).copied();
        if reached.is_none() && !library_files.contains(region.path.as_path()) {
            coverage.not_built.regions += 1;
            *not_built_files.entry(&region.path).or_default() += 1;
            continue;
        }
        let tally = tallies.entry((&region.path, item(region))).or_default();
        tally.first = Some(
            tally
                .first
                .map_or(region.start, |first| first.min(region.start)),
        );
        tally.own += usize::from(own.contains_key(region));
        match reached {
            None => {
                coverage.not_built.regions += 1;
                tally.not_built.push(region);
            }
            Some(reached) => {
                tally.library += 1;
                coverage.covered_regions += usize::from(covered);
                coverage.reached_regions += usize::from(reached);
                coverage.reached_only_by_consumers += usize::from(reached && !covered);
                if !reached && covered {
                    tally.unreached.push(region);
                } else if !reached {
                    tally.uncovered.push(region);
                }
            }
        }
    }

    coverage.consumers = consumers
        .iter()
        .map(|(name, regions)| ConsumerReach {
            name: name.clone(),
            built_regions: regions.len(),
            reached_regions: regions.values().filter(|state| state.covered).count(),
        })
        .collect();
    let relative = |path: &Path| path.strip_prefix(root).unwrap_or(path).to_owned();
    coverage.not_built.files = not_built_files
        .into_iter()
        .map(|(path, regions)| FileRegions {
            path: relative(path),
            regions,
        })
        .collect();
    for ((path, item), tally) in tallies {
        let line = tally.first.map_or(0, |first| first.line);
        let entry = |regions: usize, spans: Vec<&SourceRegion>| {
            (!spans.is_empty()).then(|| ItemRegions {
                path: relative(path),
                line,
                item: item.clone(),
                regions,
                spans: sorted_spans(spans),
            })
        };
        coverage
            .unreached
            .extend(entry(tally.library, tally.unreached));
        coverage
            .uncovered
            .extend(entry(tally.library, tally.uncovered));
        coverage
            .not_built
            .items
            .extend(entry(tally.own, tally.not_built));
    }
    for items in [
        &mut coverage.unreached,
        &mut coverage.uncovered,
        &mut coverage.not_built.items,
    ] {
        items.sort_by(|left, right| {
            (&left.path, left.line, &left.item).cmp(&(&right.path, right.line, &right.item))
        });
    }
    Ok(coverage)
}

/// The regions in measured files, without those inside `unreachable!()` or an uninhabited function.
fn retain(
    regions: HashMap<SourceRegion, RegionState>,
    measured: &HashSet<PathBuf>,
    sources: &mut HashMap<PathBuf, SourceFile>,
) -> Result<HashMap<SourceRegion, RegionState>> {
    let mut retained = HashMap::with_capacity(regions.len());
    for (region, state) in regions {
        if !measured.contains(&region.path) {
            continue;
        }
        if !sources.contains_key(&region.path) {
            sources.insert(region.path.clone(), SourceFile::read(&region.path)?);
        }
        let source = &sources[&region.path];
        if !source.is_excluded(&source.span(&region)?) {
            retained.insert(region, state);
        }
    }
    Ok(retained)
}

fn sorted_spans(mut regions: Vec<&SourceRegion>) -> Vec<Span> {
    regions.sort_by(|left, right| compare_regions(left, right));
    regions
        .into_iter()
        .map(|region| Span {
            start: [region.start.line, region.start.column],
            end: [region.end.line, region.end.column],
        })
        .collect()
}

impl fmt::Display for ConsumerCoverage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.consumers.is_empty() {
            return if self.left_out.is_empty() {
                formatter
                    .write_str("No downstream repositories are configured for consumer coverage")
            } else {
                write!(
                    formatter,
                    "No downstream repositories are measured for consumer coverage: every configured one sets coverage = false ({})",
                    self.left_out.join(", ")
                )
            };
        }
        let mut lines = vec![format!(
            "Consumer coverage of {} that consumers' builds contain: this workspace's tests cover {}, and consumers' tests reach {}.",
            count(self.library_regions, "source region"),
            self.covered_regions,
            self.reached_regions
        )];
        lines.extend(self.consumers.iter().map(|consumer| {
            if consumer.built_regions == 0 {
                return format!(
                    "  {}: its build contains none of this workspace's measured code; check that it depends on this workspace's packages",
                    consumer.name
                );
            }
            format!(
                "  {}: reaches {} of the {} its build contains",
                consumer.name,
                consumer.reached_regions,
                count(consumer.built_regions, "region")
            )
        }));
        if !self.left_out.is_empty() {
            lines.push(format!(
                "  Left out with coverage = false: {}",
                self.left_out.join(", ")
            ));
        }
        item_lines(
            &mut lines,
            "Covered by this workspace's tests but reached by no consumer",
            &self.unreached,
        );
        item_lines(&mut lines, "Covered by no run", &self.uncovered);
        lines.push(format!(
            "Reached by consumers but not covered by this workspace's tests: {}.",
            count(self.reached_only_by_consumers, "region")
        ));
        lines.push(format!(
            "Not built by any consumer: {}, in {} no consumer's build contains and {}.",
            count(self.not_built.regions, "region"),
            count(self.not_built.files.len(), "file"),
            count(self.not_built.items.len(), "item")
        ));
        lines.extend(self.not_built.files.iter().map(|file| {
            format!(
                "  {}: {}",
                file.path.display(),
                count(file.regions, "region")
            )
        }));
        lines.extend(self.not_built.items.iter().map(item_line));
        if let Some(reports) = &self.reports {
            lines.push(format!("Reports and logs are in {}.", reports.display()));
        }
        formatter.write_str(&lines.join("\n"))
    }
}

fn item_lines(lines: &mut Vec<String>, title: &str, items: &[ItemRegions]) {
    let regions: usize = items.iter().map(|item| item.spans.len()).sum();
    lines.push(format!(
        "{title}: {} in {}.",
        count(regions, "region"),
        count(items.len(), "item")
    ));
    lines.extend(items.iter().map(item_line));
}

fn item_line(item: &ItemRegions) -> String {
    let regions = if item.spans.len() == item.regions {
        match item.regions {
            1 => "its 1 region".to_owned(),
            regions => format!("all {regions} regions"),
        }
    } else {
        let spans: Vec<_> = item
            .spans
            .iter()
            .map(|span| {
                format!(
                    "{}:{}-{}:{}",
                    span.start[0], span.start[1], span.end[0], span.end[1]
                )
            })
            .collect();
        format!(
            "{} of {} regions, at {}",
            item.spans.len(),
            item.regions,
            spans.join(", ")
        )
    };
    format!(
        "  {}:{} {}: {regions}",
        item.path.display(),
        item.line,
        item.item
    )
}

/// `count` and the noun, plural unless the count is 1.
fn count(count: usize, noun: &str) -> String {
    match count {
        1 => format!("1 {noun}"),
        count => format!("{count} {noun}s"),
    }
}

#[cfg(test)]
#[path = "report/tests.rs"]
mod tests;
