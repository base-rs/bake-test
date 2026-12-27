// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

use bake::{Error, Result};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::exclusions::Exclusion;

static REPORT_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub(crate) struct CoverageReport {
    directory: PathBuf,
    path: PathBuf,
}

impl CoverageReport {
    pub(crate) fn new() -> Result<Self> {
        Self::new_in(&std::env::temp_dir())
    }

    fn new_in(temporary_directory: &Path) -> Result<Self> {
        let identifier = REPORT_ID.fetch_add(1, Ordering::Relaxed);
        let directory = temporary_directory.join(format!(
            "bake-test-coverage-{}-{identifier}",
            std::process::id()
        ));

        fs::create_dir(&directory).map_err(|error| {
            Error::new(format!(
                "failed to create temporary coverage report directory {}: {error}",
                directory.display()
            ))
        })?;

        let path = directory.join("coverage.json");
        Ok(Self { directory, path })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn read(&self, source_root: &Path, exclusions: &[Exclusion]) -> Result<Summary> {
        let report = fs::read_to_string(&self.path).map_err(|error| {
            Error::new(format!(
                "failed to read coverage report {}: {error}",
                self.path.display()
            ))
        })?;

        summarize(&report, source_root, exclusions)
    }
}

impl Drop for CoverageReport {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Position {
    pub line: usize,
    pub column: usize,
}

/// A code or expansion region of a coverage report, by its source span, which identifies it across function instantiations and reports.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SourceRegion {
    pub path: PathBuf,
    pub start: Position,
    pub end: Position,
    pub kind: usize,
}

/// The unfiltered size of a file excluded from the coverage gate.
#[derive(Debug, PartialEq, Eq)]
struct ExcludedFile {
    display: String,
    reason: String,
    regions: usize,
    covered_regions: usize,
    lines: HashSet<usize>,
}

impl ExcludedFile {
    fn new(exclusion: &Exclusion) -> Self {
        Self {
            display: exclusion.display.clone(),
            reason: exclusion.reason.clone(),
            regions: 0,
            covered_regions: 0,
            lines: HashSet::new(),
        }
    }

    fn add(&mut self, region: &SourceRegion, covered: bool) {
        self.regions += 1;
        self.covered_regions += usize::from(covered);
        self.lines.extend(region.start.line..=region.end.line);
    }

    fn describe(&self) -> String {
        let size = if self.regions == 0 {
            "no regions in this run".to_owned()
        } else {
            format!(
                "{} regions, {} covered; {} lines",
                self.regions,
                self.covered_regions,
                self.lines.len()
            )
        };

        format!("\n  {} ({size}): {}", self.display, self.reason)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Summary {
    covered_regions: usize,
    measured_regions: usize,
    uncovered_regions: Vec<SourceRegion>,
    excluded_unreachable_regions: usize,
    excluded_uninhabited_functions: usize,
    excluded_files: Vec<ExcludedFile>,
}

impl Summary {
    pub(crate) fn is_complete(&self) -> bool {
        self.uncovered_regions.is_empty()
    }

    pub(crate) fn success_message(&self) -> String {
        format!(
            "Region coverage passed: {}/{} measured source regions covered (excluded: {}){}",
            self.covered_regions,
            self.measured_regions,
            self.exclusion_counts(),
            self.excluded_files_listing(),
        )
    }

    pub(crate) fn failure_message(&self) -> String {
        let mut message = format!(
            "region coverage is {}/{} measured source regions (excluded: {}); {} source regions remain uncovered",
            self.covered_regions,
            self.measured_regions,
            self.exclusion_counts(),
            self.uncovered_regions.len(),
        );

        for region in &self.uncovered_regions {
            message.push_str(&format!(
                "\n  {}:{}:{}-{}:{}",
                region.path.display(),
                region.start.line,
                region.start.column,
                region.end.line,
                region.end.column,
            ));
        }
        message.push_str(&self.excluded_files_listing());

        message
    }

    fn exclusion_counts(&self) -> String {
        let mut counts = format!("{} unreachable regions", self.excluded_unreachable_regions);
        match self.excluded_uninhabited_functions {
            0 => {}
            1 => counts.push_str(", 1 uninhabited function"),
            count => counts.push_str(&format!(", {count} uninhabited functions")),
        }
        match self.excluded_files.len() {
            0 => {}
            1 => counts.push_str(", 1 file"),
            count => counts.push_str(&format!(", {count} files")),
        }
        counts
    }

    /// Lists every configured exclusion, so no file leaves the gate silently.
    fn excluded_files_listing(&self) -> String {
        if self.excluded_files.is_empty() {
            return String::new();
        }

        let mut listing = "\nExcluded files, not counted towards the gate:".to_owned();
        for file in &self.excluded_files {
            listing.push_str(&file.describe());
        }
        listing
    }
}

#[derive(Debug)]
pub(crate) struct SourceFile {
    text: String,
    line_starts: Vec<usize>,
    unreachable_macros: Vec<Range<usize>>,
    uninhabited_functions: Vec<UninhabitedFunction>,
}

impl SourceFile {
    pub(crate) fn read(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path).map_err(|error| {
            Error::new(format!(
                "failed to read covered source file {}: {error}",
                path.display()
            ))
        })?;

        Ok(Self::new(text))
    }

    fn new(text: String) -> Self {
        let mut line_starts = vec![0];
        for (index, byte) in text.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(index + 1);
            }
        }

        let unreachable_macros = find_unreachable_macros(&text);
        let uninhabited_functions = find_uninhabited_functions(&text);

        Self {
            text,
            line_starts,
            unreachable_macros,
            uninhabited_functions,
        }
    }

    fn offset(&self, position: Position) -> Result<usize> {
        if position.line == 0 || position.column == 0 {
            return Err(Error::new("coverage region has a zero source position"));
        }

        let Some(&line_start) = self.line_starts.get(position.line - 1) else {
            return Err(Error::new(
                "coverage region starts past the end of its source file",
            ));
        };

        let line_end = self
            .line_starts
            .get(position.line)
            .copied()
            .map(|next_line_start| next_line_start - 1)
            .unwrap_or(self.text.len());
        let offset = line_start
            .checked_add(position.column - 1)
            .ok_or_else(|| Error::new("coverage region column exceeds its source line"))?;
        if offset > line_end {
            return Err(Error::new("coverage region column exceeds its source line"));
        }

        Ok(offset)
    }

    pub(crate) fn span(&self, region: &SourceRegion) -> Result<Range<usize>> {
        let start = self.offset(region.start)?;
        let end = self.offset(region.end)?;
        if end < start {
            return Err(Error::new("coverage region ends before it starts"));
        }
        if self.text.get(start..end).is_none() {
            return Err(Error::new(
                "coverage region does not align with source text",
            ));
        }

        Ok(start..end)
    }

    pub(crate) fn is_unreachable(&self, span: &Range<usize>) -> bool {
        self.unreachable_macros
            .iter()
            .any(|macro_span| contains(macro_span, span))
    }

    /// The index of the uninhabited function, as found by [`find_uninhabited_functions`], that [holds](UninhabitedFunction::holds) `span`, if any.
    pub(crate) fn uninhabited_function(&self, span: &Range<usize>) -> Option<usize> {
        self.uninhabited_functions
            .iter()
            .position(|function| function.holds(span))
    }

    /// Whether `span` is left out of coverage, inside an `unreachable!()` call or an uninhabited function.
    pub(crate) fn is_excluded(&self, span: &Range<usize>) -> bool {
        self.is_unreachable(span) || self.uninhabited_function(span).is_some()
    }
}

fn contains(outer: &Range<usize>, inner: &Range<usize>) -> bool {
    inner.start >= outer.start && inner.end <= outer.end
}

fn summarize(report: &str, source_root: &Path, exclusions: &[Exclusion]) -> Result<Summary> {
    let json: Value = serde_json::from_str(report)
        .map_err(|error| Error::new(format!("invalid cargo-llvm-cov JSON report: {error}")))?;

    let data = json
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::new("cargo-llvm-cov JSON report has no data array"))?;
    let mut sources = HashMap::new();
    let mut regions = HashMap::<SourceRegion, bool>::new();
    let mut report_file_count = 0;
    let mut region_record_count = 0;

    for item in data {
        let files = item
            .get("files")
            .and_then(Value::as_array)
            .ok_or_else(|| Error::new("cargo-llvm-cov JSON report has no files array"))?;
        let mut item_paths = HashSet::new();

        for file in files {
            report_file_count += 1;
            let reported_path = file
                .get("filename")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::new("coverage file has no filename"))?;
            let path = resolve_source_path(Path::new(reported_path), source_root);
            item_paths.insert(path.clone());
            if !sources.contains_key(&path) {
                sources.insert(path.clone(), SourceFile::read(&path)?);
            }
        }

        let functions = item
            .get("functions")
            .and_then(Value::as_array)
            .ok_or_else(|| Error::new("cargo-llvm-cov JSON report has no functions array"))?;

        for function in functions {
            let filenames = function
                .get("filenames")
                .and_then(Value::as_array)
                .ok_or_else(|| Error::new("coverage function has no filenames array"))?;
            let function_regions = function
                .get("regions")
                .and_then(Value::as_array)
                .ok_or_else(|| Error::new("coverage function has no regions array"))?;

            for region in function_regions {
                let fields = region
                    .as_array()
                    .filter(|fields| fields.len() >= 8)
                    .ok_or_else(|| {
                        Error::new("coverage report contains an invalid source region")
                    })?;
                let file_id = json_usize_field(fields, 5, "source region file id")?;
                let Some(filename) = filenames.get(file_id).and_then(Value::as_str) else {
                    return Err(Error::new("coverage source region has an invalid file id"));
                };
                let path = resolve_source_path(Path::new(filename), source_root);
                if !item_paths.contains(&path) {
                    continue;
                }

                let kind = json_usize_field(fields, 7, "source region kind")?;
                if kind != 0 && kind != 1 {
                    continue;
                }

                region_record_count += 1;
                let region = SourceRegion {
                    path,
                    start: Position {
                        line: json_usize_field(fields, 0, "source region start line")?,
                        column: json_usize_field(fields, 1, "source region start column")?,
                    },
                    end: Position {
                        line: json_usize_field(fields, 2, "source region end line")?,
                        column: json_usize_field(fields, 3, "source region end column")?,
                    },
                    kind,
                };
                let count = json_usize_field(fields, 4, "source region execution count")?;
                regions
                    .entry(region)
                    .and_modify(|covered| *covered |= count > 0)
                    .or_insert(count > 0);
            }
        }
    }

    if report_file_count == 0 {
        return Err(Error::new(
            "cargo-llvm-cov JSON report contains no source files",
        ));
    }
    if region_record_count == 0 {
        return Err(Error::new(
            "cargo-llvm-cov JSON report contains no source regions",
        ));
    }

    let mut summary = Summary {
        covered_regions: 0,
        measured_regions: 0,
        uncovered_regions: Vec::new(),
        excluded_unreachable_regions: 0,
        excluded_uninhabited_functions: 0,
        excluded_files: exclusions.iter().map(ExcludedFile::new).collect(),
    };
    let mut uninhabited_functions = HashSet::new();

    for (region, covered) in regions {
        if let Some(index) = exclusions
            .iter()
            .position(|exclusion| exclusion.path == region.path)
        {
            summary.excluded_files[index].add(&region, covered);
            continue;
        }

        let Some(source) = sources.get(&region.path) else {
            unreachable!("coverage regions must refer to reported source files");
        };
        let span = source.span(&region)?;
        if source.is_unreachable(&span) {
            summary.excluded_unreachable_regions += 1;
        } else if let Some(function) = source.uninhabited_function(&span) {
            uninhabited_functions.insert((region.path, function));
        } else {
            summary.measured_regions += 1;
            if covered {
                summary.covered_regions += 1;
            } else {
                summary.uncovered_regions.push(region);
            }
        }
    }

    summary.excluded_uninhabited_functions = uninhabited_functions.len();
    summary.uncovered_regions.sort_by(compare_regions);

    Ok(summary)
}

pub(crate) fn compare_regions(left: &SourceRegion, right: &SourceRegion) -> std::cmp::Ordering {
    left.path
        .cmp(&right.path)
        .then_with(|| left.start.line.cmp(&right.start.line))
        .then_with(|| left.start.column.cmp(&right.start.column))
        .then_with(|| left.end.line.cmp(&right.end.line))
        .then_with(|| left.end.column.cmp(&right.end.column))
        .then_with(|| left.kind.cmp(&right.kind))
}

fn json_usize_field(fields: &[Value], index: usize, description: &str) -> Result<usize> {
    fields
        .get(index)
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| Error::new(format!("coverage {description} is invalid")))
}

pub(crate) fn resolve_source_path(reported_path: &Path, source_root: &Path) -> PathBuf {
    let path = if reported_path.is_absolute() {
        reported_path.to_owned()
    } else {
        source_root.join(reported_path)
    };

    fs::canonicalize(&path).unwrap_or(path)
}

/// Finds `unreachable!()` invocations in Rust source already validated by the compiler.
fn find_unreachable_macros(source: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut index = 0;

    while index < source.len() {
        if let Some(next) = skip_non_code(source, index) {
            index = next;
            continue;
        }

        if source[index..].starts_with("unreachable")
            && is_identifier_boundary_before(source, index)
        {
            let name_end = index + "unreachable".len();
            if is_identifier_boundary_after(source, name_end) {
                let bang = skip_trivia(source, name_end);
                if source.as_bytes().get(bang) == Some(&b'!') {
                    let opening = skip_trivia(source, bang + 1);
                    let Some(&delimiter) = source.as_bytes().get(opening) else {
                        unreachable!("compiled Rust macro invocations have an opening delimiter");
                    };
                    let closing = matching_group_end(source, opening, delimiter);
                    ranges.push(macro_path_start(source, index)..closing);
                    index = closing;
                    continue;
                }
            }
        }

        index += source[index..].chars().next().map_or(1, char::len_utf8);
    }

    ranges
}

/// Finds, in Rust source already validated by the compiler, the functions whose body is only an empty `match` on `self`, or on `*self` behind a receiver that points to `Self`, alone or in an `async` or `async move` block, with only whitespace and comments around its tokens. Such a body compiles only when `Self` is uninhabited, so the compiler has proved that the function cannot be called. Each starts at its visibility, first qualifier, or `fn`, where LLVM starts its entry region, attributes left out, and ends after its body; see [`UninhabitedFunction::holds`] for the regions it excludes.
fn find_uninhabited_functions(source: &str) -> Vec<UninhabitedFunction> {
    let mut functions = Vec::new();
    let mut index = 0;

    while index < source.len() {
        if let Some(next) = skip_non_code(source, index) {
            index = next;
            continue;
        }

        if let Some(function) = uninhabited_function(source, index) {
            index = function.end;
            functions.push(function);
            continue;
        }

        index += source[index..].chars().next().map_or(1, char::len_utf8);
    }

    functions
}

/// A function that cannot run, by its offsets in its source file.
#[derive(Debug)]
struct UninhabitedFunction {
    /// Where its visibility, first qualifier, or `fn` starts.
    start: usize,
    /// Its body's opening brace.
    body: usize,
    /// After its body's closing brace.
    end: usize,
}

impl UninhabitedFunction {
    /// Whether `span` is the function's own: its entry region, which starts where the function does, or a region in its body. A region strictly inside the signature, such as an array length, is not, as a macro given the function may have used those tokens in code of its own.
    fn holds(&self, span: &Range<usize>) -> bool {
        span.end <= self.end && (span.start == self.start || span.start >= self.body)
    }
}

/// The function whose visibility, first qualifier, or `fn` starts at `index`, if its body is only an empty `match` on `self`.
fn uninhabited_function(source: &str, index: usize) -> Option<UninhabitedFunction> {
    // Not part of an identifier, nor a raw identifier such as `r#fn`.
    if !is_identifier_boundary_before(source, index) || source[..index].ends_with("r#") {
        return None;
    }

    let mut cursor = index;
    if let Some(next) = keyword(source, cursor, "pub") {
        cursor = skip_trivia(source, next);
        if source.as_bytes().get(cursor) == Some(&b'(') {
            cursor = skip_trivia(source, matching_group_end(source, cursor, b'('));
        }
    }
    loop {
        if let Some(next) = ["const", "async", "unsafe", "safe", "default"]
            .iter()
            .find_map(|qualifier| keyword(source, cursor, qualifier))
        {
            cursor = skip_trivia(source, next);
        } else if source.as_bytes().get(cursor) == Some(&b'$') {
            // A macro template's metavariable, such as `$vis`, stands for the visibility or a qualifier, and LLVM starts the entry region there.
            cursor = skip_trivia(
                source,
                identifier_end(source, skip_trivia(source, cursor + 1))?,
            );
        } else if let Some(next) = keyword(source, cursor, "extern") {
            cursor = skip_trivia(source, next);
            if let Some(next) =
                skip_raw_string(source, cursor).or_else(|| skip_quoted_string(source, cursor))
            {
                cursor = skip_trivia(source, next);
            }
        } else {
            break;
        }
    }
    cursor = skip_trivia(source, keyword(source, cursor, "fn")?);
    // The name, or in a macro template, the metavariable that stands for it.
    if source.as_bytes().get(cursor) == Some(&b'$') {
        cursor = skip_trivia(source, cursor + 1);
    }
    cursor = identifier_end(source, cursor)?;
    let parameters = cursor;

    let body = signature_end(source, cursor)?;
    let mut cursor = skip_trivia(source, body + 1);
    if let Some(next) = keyword(source, cursor, "async") {
        cursor = skip_trivia(source, next);
        if let Some(next) = keyword(source, cursor, "move") {
            cursor = skip_trivia(source, next);
        }
        cursor = punctuation(source, cursor, b'{')?;
        cursor = empty_match_on_self_end(source, cursor, parameters)?;
        cursor = punctuation(source, cursor, b'}')?;
    } else {
        cursor = empty_match_on_self_end(source, cursor, parameters)?;
    }
    if source.as_bytes().get(cursor) != Some(&b'}') {
        return None;
    }
    Some(UninhabitedFunction {
        start: index,
        body,
        end: cursor + 1,
    })
}

/// The offset of the opening brace of the body of the function whose signature continues at `index`, or `None` if it has none, as in a trait's declaration; braces inside parentheses or brackets, such as in an array length, are skipped. Angle brackets are not tracked, as `->` and comparisons make them ambiguous, so a brace at the top level of a generic argument, as in `-> A<{ 1 }>`, is taken for the body, which then does not match: the function is measured, never wrongly excluded. Likewise only ASCII whitespace counts between tokens.
fn signature_end(source: &str, mut index: usize) -> Option<usize> {
    let mut depth = 0usize;
    while index < source.len() {
        if let Some(next) = skip_non_code(source, index) {
            index = next;
            continue;
        }

        match source.as_bytes()[index] {
            b'{' if depth == 0 => return Some(index),
            b';' if depth == 0 => return None,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.checked_sub(1)?,
            _ => {}
        }
        index += source[index..].chars().next().map_or(1, char::len_utf8);
    }

    None
}

/// The offset after `match self {}` or `match *self {}` starting at `index`, past the trivia that follows it.
/// `*self` is accepted only when the receiver, in the parameters at `parameters`, points to `Self`, as then `*self` is `Self`; with a `self` by value, `*self` dereferences through the type's own `Deref`, or a raw pointer, and an inhabited type can have either.
fn empty_match_on_self_end(source: &str, index: usize, parameters: usize) -> Option<usize> {
    let mut cursor = skip_trivia(
        source,
        keyword(source, skip_trivia(source, index), "match")?,
    );
    if source.as_bytes().get(cursor) == Some(&b'*') {
        if !points_to_self(source, parameters)? {
            return None;
        }
        cursor = skip_trivia(source, cursor + 1);
    }
    cursor = skip_trivia(source, keyword(source, cursor, "self")?);
    cursor = punctuation(source, cursor, b'{')?;
    punctuation(source, cursor, b'}')
}

/// Whether the receiver of the parameters that follow the generics at `index` points to `Self`: `&self` or `&mut self`, with or without a lifetime, or `self` typed as a reference to `Self`, `Box<Self>`, `Rc<Self>`, `Arc<Self>`, or a `Pin` of a reference to `Self`; `None` if the parameters cannot be read.
fn points_to_self(source: &str, index: usize) -> Option<bool> {
    let bytes = source.as_bytes();
    let mut cursor = skip_trivia(source, index);
    if bytes.get(cursor) == Some(&b'<') {
        cursor = skip_trivia(source, generics_end(source, cursor)?);
    }
    cursor = punctuation(source, cursor, b'(')?;

    if let Some(next) = punctuation(source, cursor, b'&') {
        cursor = next;
        if bytes.get(cursor) == Some(&b'\'') {
            cursor += 1;
            while bytes
                .get(cursor)
                .is_some_and(|byte| is_identifier_byte(*byte))
            {
                cursor += 1;
            }
            cursor = skip_trivia(source, cursor);
        }
        if let Some(next) = keyword(source, cursor, "mut") {
            cursor = skip_trivia(source, next);
        }
        return keyword(source, cursor, "self").map(|_| true);
    }

    let typed = punctuation(
        source,
        skip_trivia(source, keyword(source, cursor, "self")?),
        b':',
    );
    let Some(start) = typed else {
        return Some(false);
    };
    let end = bytes[start..]
        .iter()
        .position(|byte| matches!(byte, b',' | b')'))
        .map_or(source.len(), |length| start + length);
    let receiver: String = source[start..end]
        .chars()
        .filter(|character| !character.is_ascii_whitespace())
        .collect();
    Some(
        matches!(receiver.as_str(), "&Self" | "&mutSelf") || {
            let Some((pointer, pointee)) = receiver
                .strip_suffix('>')
                .and_then(|receiver| receiver.split_once('<'))
            else {
                return Some(false);
            };
            let pointee_is_self = if is_standard(pointer, &["pin"], "Pin") {
                matches!(pointee, "&Self" | "&mutSelf")
            } else {
                pointee == "Self"
            };
            pointee_is_self
                && (is_standard(pointer, &["boxed"], "Box")
                    || is_standard(pointer, &["rc"], "Rc")
                    || is_standard(pointer, &["sync"], "Arc")
                    || is_standard(pointer, &["pin"], "Pin"))
        },
    )
}

/// Whether `path` names the standard library's `name`, in one of `modules`, as `name` or a path to it through `std`, `core`, or `alloc`, with or without a leading `::`.
fn is_standard(path: &str, modules: &[&str], name: &str) -> bool {
    let path = path.strip_prefix("::").unwrap_or(path);
    path == name
        || ["std", "core", "alloc"].iter().any(|root| {
            modules
                .iter()
                .any(|module| path == format!("{root}::{module}::{name}"))
        })
}

/// The offset after the generics that open at `index`, skipping groups and the `>` of `->`.
fn generics_end(source: &str, mut index: usize) -> Option<usize> {
    let mut depth = 0usize;
    while index < source.len() {
        if let Some(next) = skip_non_code(source, index) {
            index = next;
            continue;
        }

        match source.as_bytes()[index] {
            b'-' if source.as_bytes().get(index + 1) == Some(&b'>') => index += 1,
            b'<' => depth += 1,
            b'>' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
            }
            delimiter @ (b'(' | b'[' | b'{') => {
                index = matching_group_end(source, index, delimiter);
                continue;
            }
            _ => {}
        }
        index += source[index..].chars().next().map_or(1, char::len_utf8);
    }

    None
}

/// The offset after the keyword `word` at `index`, if it is there as a whole word.
fn keyword(source: &str, index: usize, word: &str) -> Option<usize> {
    let end = index + word.len();
    (source[index..].starts_with(word) && is_identifier_boundary_after(source, end)).then_some(end)
}

/// The offset after the trivia that follows the byte `byte` at `index`, if it is there.
fn punctuation(source: &str, index: usize, byte: u8) -> Option<usize> {
    (source.as_bytes().get(index) == Some(&byte)).then(|| skip_trivia(source, index + 1))
}

/// The offset after the identifier, raw or not, at `index`, if there is one.
fn identifier_end(source: &str, index: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let start = if bytes.get(index..index + 2) == Some(b"r#") {
        index + 2
    } else {
        index
    };
    if !bytes
        .get(start)
        .is_some_and(|byte| is_identifier_byte(*byte) && !byte.is_ascii_digit())
    {
        return None;
    }
    let mut end = start;
    while bytes.get(end).is_some_and(|byte| is_identifier_byte(*byte)) {
        end += 1;
    }
    Some(end)
}

fn is_identifier_boundary_before(source: &str, index: usize) -> bool {
    index == 0 || !is_identifier_byte(source.as_bytes()[index - 1])
}

fn is_identifier_boundary_after(source: &str, index: usize) -> bool {
    source
        .as_bytes()
        .get(index)
        .is_none_or(|byte| !is_identifier_byte(*byte))
}

fn is_identifier_byte(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphanumeric() || byte >= 0x80
}

fn skip_trivia(source: &str, mut index: usize) -> usize {
    loop {
        while source
            .as_bytes()
            .get(index)
            .is_some_and(u8::is_ascii_whitespace)
        {
            index += 1;
        }

        let Some(next) = skip_comment(source, index) else {
            return index;
        };
        index = next;
    }
}

fn skip_non_code(source: &str, index: usize) -> Option<usize> {
    if let Some(next) = skip_comment(source, index) {
        return Some(next);
    }
    if let Some(next) = skip_raw_string(source, index) {
        return Some(next);
    }
    if let Some(next) = skip_quoted_string(source, index) {
        return Some(next);
    }
    skip_character_literal(source, index)
}

fn skip_comment(source: &str, index: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    if bytes.get(index..index + 2) == Some(b"//") {
        return Some(
            bytes[index..]
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(source.len(), |offset| index + offset + 1),
        );
    }
    if bytes.get(index..index + 2) != Some(b"/*") {
        return None;
    }

    let mut depth = 1;
    let mut cursor = index + 2;
    while cursor < bytes.len() {
        if bytes.get(cursor..cursor + 2) == Some(b"/*") {
            depth += 1;
            cursor += 2;
        } else if bytes.get(cursor..cursor + 2) == Some(b"*/") {
            depth -= 1;
            cursor += 2;
            if depth == 0 {
                return Some(cursor);
            }
        } else {
            cursor += 1;
        }
    }

    unreachable!("compiled Rust source has closed block comments");
}

fn skip_raw_string(source: &str, index: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let raw_prefix = if bytes.get(index..index + 2) == Some(b"br")
        || bytes.get(index..index + 2) == Some(b"cr")
    {
        index + 1
    } else if bytes.get(index) == Some(&b'r') {
        index
    } else {
        return None;
    };

    let mut quote = raw_prefix + 1;
    while bytes.get(quote) == Some(&b'#') {
        quote += 1;
    }
    if bytes.get(quote) != Some(&b'"') {
        return None;
    }

    let hashes = quote - raw_prefix - 1;
    let mut cursor = quote + 1;
    while cursor < bytes.len() {
        if bytes[cursor] == b'"'
            && bytes
                .get(cursor + 1..cursor + 1 + hashes)
                .is_some_and(|suffix| suffix.iter().all(|byte| *byte == b'#'))
        {
            return Some(cursor + 1 + hashes);
        }
        cursor += 1;
    }

    unreachable!("compiled Rust source has closed raw strings");
}

fn skip_quoted_string(source: &str, index: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let quote = match bytes.get(index) {
        Some(b'"') => index,
        Some(b'b' | b'c') if bytes.get(index + 1) == Some(&b'"') => index + 1,
        _ => return None,
    };

    let mut cursor = quote + 1;
    while cursor < bytes.len() {
        match bytes[cursor] {
            b'\\' => cursor = (cursor + 2).min(bytes.len()),
            b'"' => return Some(cursor + 1),
            _ => cursor += 1,
        }
    }

    unreachable!("compiled Rust source has closed strings");
}

fn skip_character_literal(source: &str, index: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let quote = match bytes.get(index) {
        Some(b'\'') => index,
        Some(b'b') if bytes.get(index + 1) == Some(&b'\'') => index + 1,
        _ => return None,
    };

    // An escape, or one character, then the closing quote; anything else, such as `'a` or `'label:`, is a lifetime or a label.
    let mut cursor = quote + 1;
    if bytes.get(cursor) == Some(&b'\\') {
        cursor += 2;
        while bytes
            .get(cursor)
            .is_some_and(|byte| *byte != b'\'' && *byte != b'\n')
        {
            cursor += 1;
        }
    } else {
        cursor += source[cursor..].chars().next().map_or(0, char::len_utf8);
    }

    (bytes.get(cursor) == Some(&b'\'')).then_some(cursor + 1)
}

fn matching_group_end(source: &str, opening: usize, delimiter: u8) -> usize {
    let closing = match delimiter {
        b'(' => b')',
        b'[' => b']',
        b'{' => b'}',
        _ => unreachable!("macro invocation starts with a group delimiter"),
    };
    let mut stack = vec![closing];
    let mut index = opening + 1;

    while index < source.len() {
        if let Some(next) = skip_non_code(source, index) {
            index = next;
            continue;
        }

        match source.as_bytes()[index] {
            b'(' => stack.push(b')'),
            b'[' => stack.push(b']'),
            b'{' => stack.push(b'}'),
            b')' | b']' | b'}' => {
                if stack.pop() != Some(source.as_bytes()[index]) {
                    unreachable!("compiled Rust macro token trees have balanced delimiters");
                }
                if stack.is_empty() {
                    return index + 1;
                }
            }
            _ => {}
        }

        index += source[index..].chars().next().map_or(1, char::len_utf8);
    }

    unreachable!("compiled Rust macro token trees have closing delimiters");
}

fn macro_path_start(source: &str, index: usize) -> usize {
    let bytes = source.as_bytes();
    let mut start = index;
    loop {
        if start >= 2 && bytes.get(start - 2..start) == Some(b"r#") {
            return start - 2;
        }

        if start < 2 || bytes.get(start - 2..start) != Some(b"::") {
            return start;
        }

        let mut segment_start = start - 2;
        while segment_start > 0 && is_identifier_byte(bytes[segment_start - 1]) {
            segment_start -= 1;
        }
        if segment_start == start - 2 {
            return start - 2;
        }
        start = segment_start;
    }
}

#[cfg(test)]
#[path = "coverage/tests.rs"]
mod tests;
