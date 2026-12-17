//! Content-aligned comparison of two documents that may differ in form and
//! structure: a draft against the filed version, one quarter against the next.
//!
//! `diff` pairs blocks by position and suits an edit of one file. `compare`
//! instead pairs tables and paragraphs by content, so inserted, deleted, and
//! reordered tables stay aligned; inside a table pair it matches rows by their
//! account label (footnote markers and company-name forms ignored), detects
//! rows that moved, and matches columns by their headers when the column
//! counts differ. Numbers are compared as numbers and get a delta.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use serde::Serialize;

use crate::difflib::{Matcher, Tag};
use crate::doc::{BLOCK_TEXT_TAGS, Doc, Table, is_scaffold};
use crate::text::{collapse, compact, header_info, node_text, node_text_outside_tables as own_text, prefix};
use crate::xml::NodeId;

mod html;
pub use html::render_html;

// ---------------------------------------------------------------------------
// units

#[derive(Debug, Clone)]
struct Unit {
    /// `Some(index)` for a table, `None` for a text block.
    table: Option<usize>,
    node: NodeId,
    tag: String,
    text: String,
    line: usize,
    section: String,
}

/// `Some((number, title))` when a line opens a numbered note: "12. 종속기업투자".
/// A heading is short and is not a sentence; "3.1." is a subsection.
pub(crate) fn note_heading(line: &str) -> Option<(u32, String)> {
    let first = line.trim_start_matches(|c: char| c.is_whitespace());
    let digits: String = first.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() || digits.len() > 2 {
        return None;
    }
    let rest = first[digits.len()..].strip_prefix('.')?;
    if rest.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let rest = rest.trim();
    if rest.chars().count() > 40 || rest.ends_with("다.") || rest.ends_with('.') {
        return None;
    }
    let title: String = rest.chars().take_while(|&c| c != '(').collect::<String>().trim().to_owned();
    if title.is_empty() {
        return None;
    }
    Some((digits.parse().ok()?, title))
}

/// Note headings anywhere in a paragraph, with the 0-based line each starts.
fn note_headings(text: &str) -> Vec<(usize, u32, String)> {
    text.lines().enumerate().filter_map(|(i, l)| note_heading(l).map(|(n, t)| (i, n, t))).collect()
}

/// Notes run upward; a heading far ahead of the current note is a numbered list item.
pub(crate) fn next_note(current: Option<u32>, n: u32) -> bool {
    current.is_none_or(|c| n > c && n <= c + 5)
}

fn units(doc: &Doc) -> Vec<Unit> {
    struct Walk<'a> {
        doc: &'a Doc,
        region: String,
        note: Option<(u32, String)>,
        out: Vec<Unit>,
    }
    impl Walk<'_> {
        fn section(&self) -> String {
            match &self.note {
                Some((n, t)) => format!("{n}. {t}"),
                None => self.region.clone(),
            }
        }
        /// Tables inside `node` (in a cell or a paragraph) follow it as units
        /// of their own; the enclosing text shows only a placeholder for them.
        fn nested_tables(&mut self, node: NodeId) {
            let doc = self.doc;
            for n in doc.tree.iter_tag(node, "TABLE").into_iter().filter(|&n| n != node) {
                if let Some(t) = doc.table_for_node(n) {
                    let section = self.section();
                    self.out.push(Unit {
                        table: Some(t.index),
                        node: n,
                        tag: "TABLE".into(),
                        text: String::new(),
                        line: doc.line(doc.tree.node(n).start),
                        section,
                    });
                }
            }
        }
        fn walk(&mut self, node: NodeId) {
            let doc = self.doc;
            let tree = &doc.tree;
            for &child in tree.children(node) {
                let tag = tree.tag(child);
                if is_scaffold(tag) || tag == "DOCUMENT-HEADER" {
                    continue;
                }
                let line = doc.line(tree.node(child).start);
                if let Some(t) = doc.table_for_node(child) {
                    let section = self.section();
                    self.out.push(Unit {
                        table: Some(t.index),
                        node: child,
                        tag: tag.into(),
                        text: String::new(),
                        line,
                        section,
                    });
                    self.nested_tables(child);
                } else if BLOCK_TEXT_TAGS.contains(&tag) {
                    let text = own_text(tree, child);
                    if compact(&text).is_empty() {
                        continue;
                    }
                    if compact(&text) == crate::text::NESTED_TABLE_MARK {
                        // A wrapper around a table only: its tables are the content.
                        self.nested_tables(child);
                        continue;
                    }
                    // A heading on the first line opens its paragraph's note; one
                    // further down (after a line break) opens the next unit's.
                    let mut later = None;
                    if tag == "P" {
                        for (at, n, title) in note_headings(&text) {
                            let current = later.as_ref().or(self.note.as_ref()).map(|(c, _)| *c);
                            if !next_note(current, n) {
                                continue;
                            }
                            if at == 0 && later.is_none() {
                                self.note = Some((n, title));
                            } else {
                                later = Some((n, title));
                            }
                        }
                    }
                    let section = self.section();
                    self.out.push(Unit { table: None, node: child, tag: tag.into(), text, line, section });
                    self.nested_tables(child);
                    if later.is_some() {
                        self.note = later;
                    }
                } else {
                    let region = match tag {
                        "COVER" => Some("표지".to_owned()),
                        "TOC" => Some("목차".to_owned()),
                        t if t == "PART" || t.starts_with("SECTION-") => tree
                            .child_tag(child, "TITLE")
                            .map(|n| collapse(&node_text(tree, n, false)))
                            .filter(|s| !s.is_empty()),
                        _ => None,
                    };
                    if let Some(region) = region {
                        let saved = (self.region.clone(), self.note.clone());
                        // A new top-level region restarts note numbering; a nested one keeps it.
                        if !tag.starts_with("SECTION-") || tag == "SECTION-1" {
                            self.note = None;
                        }
                        self.region = region;
                        self.walk(child);
                        if tag == "SECTION-1" || tag == "COVER" || tag == "TOC" || tag == "PART" {
                            (self.region, self.note) = saved;
                        }
                    } else {
                        self.walk(child);
                    }
                }
            }
        }
    }
    let mut w = Walk { doc, region: String::new(), note: None, out: Vec::new() };
    w.walk(doc.root());
    w.out
}

// ---------------------------------------------------------------------------
// normalization and similarity

/// Row and column matching key: whitespace, footnote markers, and the
/// spelling of "주식회사" do not distinguish entries.
fn match_key(text: &str) -> String {
    let mut s = compact(text);
    for form in ["주식회사", "(주)", "（주）"] {
        s = s.replace(form, "㈜");
    }
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        // (*1) (*2) (주1) and similar markers.
        if chars[i] == '(' {
            let mut j = i + 1;
            if j < chars.len() && (chars[j] == '*' || chars[j] == '주') {
                j += 1;
                let digits = chars[j..].iter().take_while(|c| c.is_ascii_digit()).count();
                if digits > 0 && chars.get(j + digits) == Some(&')') {
                    i = j + digits + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn ratio(a: &str, b: &str) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    Matcher::new(&a, &b).ratio()
}

fn trigrams(text: &str) -> HashSet<(char, char, char)> {
    let c: Vec<char> = compact(text).chars().collect();
    if c.len() < 3 {
        return c.iter().map(|&x| (x, '\0', '\0')).collect();
    }
    c.windows(3).map(|w| (w[0], w[1], w[2])).collect()
}

/// Largest changed region (left x right keys) searched for similar pairs.
const MAX_PAIRING_WORK: usize = 40_000;

/// Pair two key lists in order: exact runs first, then within each changed
/// region the most similar keys (ratio >= 0.5), keeping order on the left.
fn pair_keys(a: &[String], b: &[String]) -> Vec<(Option<usize>, Option<usize>)> {
    let mut out = Vec::new();
    for (tag, i1, i2, j1, j2) in Matcher::new(a, b).opcodes() {
        if tag == Tag::Equal {
            out.extend((0..i2 - i1).map(|k| (Some(i1 + k), Some(j1 + k))));
            continue;
        }
        if (i2 - i1) * (j2 - j1) > MAX_PAIRING_WORK {
            // Too large to search: pair by position, the rest one-sided.
            let n = (i2 - i1).min(j2 - j1);
            out.extend((0..n).map(|k| (Some(i1 + k), Some(j1 + k))));
            out.extend((i1 + n..i2).map(|i| (Some(i), None)));
            out.extend((j1 + n..j2).map(|j| (None, Some(j))));
            continue;
        }
        let mut cand: Vec<(f64, usize, usize)> = Vec::new();
        for (i, ka) in a.iter().enumerate().take(i2).skip(i1) {
            for (j, kb) in b.iter().enumerate().take(j2).skip(j1) {
                if ka.is_empty() || kb.is_empty() {
                    continue;
                }
                let r = ratio(ka, kb);
                if r >= 0.5 {
                    cand.push((r, i, j));
                }
            }
        }
        cand.sort_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)));
        let (mut left, mut used): (HashMap<usize, usize>, HashSet<usize>) = (HashMap::new(), HashSet::new());
        for (_, i, j) in cand {
            if left.contains_key(&i) || used.contains(&j) {
                continue;
            }
            // Keep the pairing monotonic so rows never cross.
            let crosses = left.iter().any(|(&pi, &pj)| (pi < i) != (pj < j));
            if crosses {
                continue;
            }
            left.insert(i, j);
            used.insert(j);
        }
        let mut pending: Vec<usize> = (j1..j2).filter(|j| !used.contains(j)).collect();
        for i in i1..i2 {
            if let Some(&j) = left.get(&i) {
                // Unpaired right-hand keys that come before this pair go first.
                let (before, after): (Vec<usize>, Vec<usize>) = pending.into_iter().partition(|&p| p < j);
                out.extend(before.into_iter().map(|p| (None, Some(p))));
                pending = after;
                out.push((Some(i), Some(j)));
            } else {
                out.push((Some(i), None));
            }
        }
        out.extend(pending.into_iter().map(|p| (None, Some(p))));
    }
    out
}

// ---------------------------------------------------------------------------
// numbers

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Num {
    mantissa: i128,
    scale: u32,
    percent: bool,
    /// Written as a dash: nil, in whatever unit the other side has.
    nil: bool,
}

/// A figure as preparers write it: `1,234`, `(1,234)`, `-1,234`, `△1,234`,
/// `12.5%`, or `-` for nil.
fn parse_number(text: &str) -> Option<Num> {
    let s = compact(text);
    if s == "-" || s == "－" || s == "−" {
        return Some(Num { mantissa: 0, scale: 0, percent: false, nil: true });
    }
    let (s, percent) = match s.strip_suffix('%') {
        Some(rest) => (rest.to_owned(), true),
        None => (s, false),
    };
    let (body, neg) = if let Some(inner) = s.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        (inner.to_owned(), true)
    } else if let Some(rest) = s.strip_prefix(['-', '△', '▲', '－', '−']) {
        (rest.to_owned(), true)
    } else {
        (s, false)
    };
    let body = body.replace(',', "");
    let (int, frac) = body.split_once('.').unwrap_or((&body, ""));
    if int.is_empty() && frac.is_empty() {
        return None;
    }
    if !int.bytes().all(|b| b.is_ascii_digit())
        || !frac.bytes().all(|b| b.is_ascii_digit())
        // 18 digits keep every rescaled value inside i128.
        || int.len() + frac.len() > 18
    {
        return None;
    }
    let digits = format!("{int}{frac}");
    let mantissa: i128 = if digits.is_empty() { 0 } else { digits.parse().ok()? };
    Some(Num {
        mantissa: if neg { -mantissa } else { mantissa },
        scale: u32::try_from(frac.len()).ok()?,
        percent,
        nil: false,
    })
}

fn rescale(n: Num, scale: u32) -> i128 {
    n.mantissa * 10i128.pow(scale - n.scale)
}

fn group_thousands(digits: &str) -> String {
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// `other - base` with a sign and thousands separators, or `None` when either is
/// not a number or when they differ in unit (`12%` and `12`, or `5` and `0%`).
/// Nil written as a dash has any unit.
fn delta(base: &str, other: &str) -> Option<String> {
    let (a, b) = (parse_number(base)?, parse_number(other)?);
    if a.percent != b.percent && !a.nil && !b.nil {
        return None;
    }
    let scale = a.scale.max(b.scale);
    let d = rescale(b, scale) - rescale(a, scale);
    let abs = d.unsigned_abs().to_string();
    let abs = format!("{abs:0>width$}", width = scale as usize + 1);
    let (int, frac) = abs.split_at(abs.len() - scale as usize);
    let mut s = String::from(match d.cmp(&0) {
        std::cmp::Ordering::Less => "-",
        std::cmp::Ordering::Greater => "+",
        std::cmp::Ordering::Equal => "",
    });
    s.push_str(&group_thousands(int));
    if !frac.is_empty() {
        s.push('.');
        s.push_str(frac);
    }
    if a.percent || b.percent {
        s.push_str("%p");
    }
    Some(s)
}

/// A bare year (`2024`): a figure by its form, but a label by its meaning.
fn is_year(text: &str) -> bool {
    let s = compact(text);
    s.len() == 4 && s.parse::<u32>().is_ok_and(|y| (1900..=2100).contains(&y))
}

/// `other - base` over the magnitude of `base`, as a signed percentage with one
/// decimal, or two significant digits below 0.1% so a small change never reads
/// as none. `None` when there is no [`delta`], when `base` is zero, or when both
/// are years.
fn rate(base: &str, other: &str) -> Option<String> {
    delta(base, other)?;
    if is_year(base) && is_year(other) {
        return None;
    }
    let (a, b) = (parse_number(base)?, parse_number(other)?);
    let scale = a.scale.max(b.scale);
    let (x, y) = (rescale(a, scale), rescale(b, scale));
    if x == 0 || x == y {
        return None;
    }
    let pct = (y - x) as f64 / x.unsigned_abs() as f64 * 100.0;
    let size = pct.abs();
    let mut places = 1;
    if size < 0.1 {
        let mut scaled = size * 100.0;
        places = 2;
        while scaled < 10.0 && places < 20 {
            scaled *= 10.0;
            places += 1;
        }
    }
    let digits = format!("{size:.places$}");
    let (int, frac) = digits.split_once('.').unwrap_or((&digits, "0"));
    Some(format!("{}{}.{frac}%", if pct < 0.0 { '-' } else { '+' }, group_thousands(int)))
}

// ---------------------------------------------------------------------------
// result model

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Side {
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_code: Option<String>,
    pub tables: usize,
    pub text_blocks: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Same,
    Changed,
    OnlyBase,
    OnlyOther,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Location {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<usize>,
    pub line: usize,
    pub tag: String,
    /// The table's first text, or the paragraph's opening words.
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CellKind {
    /// Both are numbers and differ.
    Value,
    /// The same number written differently (`1,000` and `1000`, `-` and an empty cell).
    Format,
    Text,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CellChange {
    pub kind: CellKind,
    pub base: String,
    pub other: String,
    pub row_label: String,
    pub column: String,
    pub base_text: String,
    pub other_text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta: Option<String>,
    /// `delta` over the magnitude of the base value; absent for a base of zero
    /// and between two bare years.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RowKind {
    OnlyBase,
    OnlyOther,
    /// The same entry at a different position.
    Moved,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RowChange {
    pub kind: RowKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnChange {
    pub kind: RowKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other: Option<usize>,
    pub header: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Fragment {
    pub base: String,
    pub other: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TextChange {
    pub base: String,
    pub other: String,
    pub fragments: Vec<Fragment>,
}

/// Grid alignment kept for rendering: which rows and columns correspond.
#[derive(Debug, Clone, Default)]
pub struct TableAlignment {
    /// 0-based row pairs.
    pub rows: Vec<(Option<usize>, Option<usize>)>,
    pub moved: HashSet<(usize, usize)>,
    /// 1-based base column -> other column.
    pub cols: HashMap<usize, usize>,
    /// Changed cells as (base row, base col) and (other row, other col), 1-based.
    pub changed: Vec<((usize, usize), (usize, usize))>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub kind: &'static str,
    pub status: Status,
    pub section: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<Location>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other: Option<Location>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cells: Vec<CellChange>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<RowChange>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<ColumnChange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<TextChange>,
    /// The pair sits at different places in the two documents (a reordered table).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub moved: bool,
    #[serde(skip)]
    pub alignment: Option<TableAlignment>,
    #[serde(skip)]
    base_node: Option<NodeId>,
    #[serde(skip)]
    other_node: Option<NodeId>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub items: usize,
    pub same: usize,
    pub changed: usize,
    pub only_base: usize,
    pub only_other: usize,
    pub tables_changed: usize,
    pub text_changed: usize,
    pub value_changes: usize,
    pub text_cell_changes: usize,
    pub format_changes: usize,
    pub row_changes: usize,
    pub column_changes: usize,
    pub moved_tables: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    pub base: Side,
    pub other: Side,
    pub summary: Summary,
    pub items: Vec<Item>,
}

// ---------------------------------------------------------------------------
// table comparison

/// A table's cells on its grid. Each cell's text is extracted once; a span
/// shares it across the positions it covers, so wide spans cost no extra text.
struct Grid<'t> {
    table: &'t Table,
    /// Text of each cell, by its index in `Table::cells`.
    texts: Vec<String>,
    rows: usize,
    header_rows: usize,
}

impl Grid<'_> {
    /// Text of the cell that starts at a 0-based position; `None` where a span covers it.
    fn origin(&self, r: usize, c: usize) -> Option<&str> {
        let i = (*self.table.grid.get(r)?.get(c)?)?;
        let cell = &self.table.cells[i];
        ((cell.row, cell.col) == (r + 1, c + 1)).then(|| self.texts[i].as_str())
    }

    /// Text of whichever cell covers a 0-based position, for labels.
    fn covering(&self, r: usize, c: usize) -> &str {
        self.table.grid.get(r).and_then(|row| row.get(c)).copied().flatten().map_or("", |i| self.texts[i].as_str())
    }

    fn row(&self, r: usize) -> impl Iterator<Item = &str> {
        (0..self.table.ncols()).filter_map(move |c| self.origin(r, c))
    }
}

fn grid<'t>(doc: &Doc, t: &'t Table) -> Grid<'t> {
    let tree = &doc.tree;
    if t.oversized || t.grid.len() != t.rows.len() {
        // No usable grid (oversized or irregular): compare the table as a whole only.
        return Grid { table: t, texts: Vec::new(), rows: 0, header_rows: 0 };
    }
    let texts = t.cells.iter().map(|c| own_text(tree, c.node)).collect();
    let nr = t.rows.len();
    let thead = t.rows.iter().take_while(|&&r| tree.node(r).parent.is_some_and(|p| tree.tag(p) == "THEAD")).count();
    let header_rows = if thead > 0 { thead } else { nr.min(2) };
    Grid { table: t, texts, rows: nr, header_rows }
}

fn row_key(g: &Grid, r: usize) -> String {
    g.row(r).map(match_key).find(|k| !k.is_empty()).unwrap_or_default()
}

fn row_label(g: &Grid, r: usize) -> String {
    let text = (0..g.table.ncols()).map(|c| collapse(g.covering(r, c))).find(|t| !t.is_empty()).unwrap_or_default();
    prefix(&text, 60)
}

fn col_header(g: &Grid, c: usize) -> String {
    let parts: Vec<String> = (0..g.header_rows)
        .map(|r| collapse(g.covering(r, c)))
        .filter(|t| !t.is_empty() && parse_number(t).is_none())
        .collect();
    let mut out: Vec<String> = Vec::new();
    for p in parts {
        if out.last() != Some(&p) {
            out.push(p);
        }
    }
    prefix(&out.join(" / "), 60)
}

fn row_text(g: &Grid, r: usize) -> String {
    prefix(&g.row(r).map(collapse).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" | "), 160)
}

fn cell_change(base: &str, other: &str) -> Option<(CellKind, Option<String>)> {
    if compact(base) == compact(other) {
        return None;
    }
    // Only footnote markers or the spelling of 주식회사 differ.
    if parse_number(base).is_none() && parse_number(other).is_none() && match_key(base) == match_key(other) {
        return Some((CellKind::Format, None));
    }
    match (parse_number(base), parse_number(other)) {
        (Some(a), Some(b)) => {
            let s = a.scale.max(b.scale);
            if rescale(a, s) == rescale(b, s) && (a.percent == b.percent || a.mantissa == 0) {
                Some((CellKind::Format, None))
            } else {
                Some((CellKind::Value, delta(base, other)))
            }
        }
        (Some(n), None) | (None, Some(n))
            if n.mantissa == 0 && compact(if parse_number(base).is_some() { other } else { base }).is_empty() =>
        {
            Some((CellKind::Format, None))
        }
        _ => Some((CellKind::Text, None)),
    }
}

fn compare_tables(bdoc: &Doc, bt: &Table, odoc: &Doc, ot: &Table, item: &mut Item) {
    let (bg, og) = (grid(bdoc, bt), grid(odoc, ot));
    let bk: Vec<String> = (0..bg.rows).map(|r| row_key(&bg, r)).collect();
    let ok: Vec<String> = (0..og.rows).map(|r| row_key(&og, r)).collect();
    let mut rows = pair_keys(&bk, &ok);
    // A row that moved: unpaired on both sides with the same key.
    let mut moved = HashSet::new();
    let lefts: Vec<usize> = rows.iter().enumerate().filter(|(_, p)| p.1.is_none()).map(|(k, _)| k).collect();
    let rights: Vec<usize> = rows.iter().enumerate().filter(|(_, p)| p.0.is_none()).map(|(k, _)| k).collect();
    let mut drop = HashSet::new();
    for &l in &lefts {
        let i = rows[l].0.expect("left entry");
        if bk[i].is_empty() {
            continue;
        }
        if let Some(&r) = rights.iter().find(|&&r| !drop.contains(&r) && ok[rows[r].1.expect("right entry")] == bk[i]) {
            let j = rows[r].1.expect("right entry");
            rows[l] = (Some(i), Some(j));
            drop.insert(r);
            moved.insert((i, j));
        }
    }
    let rows: Vec<(Option<usize>, Option<usize>)> =
        rows.into_iter().enumerate().filter(|(k, _)| !drop.contains(k)).map(|(_, p)| p).collect();
    // Columns: identity when the widths agree, else by header text.
    let (bn, on) = (bt.ncols(), ot.ncols());
    let mut cols: HashMap<usize, usize> = HashMap::new();
    if bn == on {
        cols.extend((1..=bn).map(|c| (c, c)));
    } else {
        let bh: Vec<String> = (0..bn).map(|c| match_key(&col_header(&bg, c))).collect();
        let oh: Vec<String> = (0..on).map(|c| match_key(&col_header(&og, c))).collect();
        for (a, b) in pair_keys(&bh, &oh) {
            if let (Some(a), Some(b)) = (a, b) {
                cols.insert(a + 1, b + 1);
            }
        }
        if bn > 0 && on > 0 && !cols.values().any(|&v| v == 1) {
            cols.insert(1, 1);
        }
        for c in 1..=bn {
            if !cols.contains_key(&c) {
                item.columns.push(ColumnChange {
                    kind: RowKind::OnlyBase,
                    base: Some(c),
                    other: None,
                    header: col_header(&bg, c - 1),
                });
            }
        }
        let mapped: HashSet<usize> = cols.values().copied().collect();
        for c in 1..=on {
            if !mapped.contains(&c) {
                item.columns.push(ColumnChange {
                    kind: RowKind::OnlyOther,
                    base: None,
                    other: Some(c),
                    header: col_header(&og, c - 1),
                });
            }
        }
    }
    let mut changed = Vec::new();
    let mut bcols: Vec<usize> = cols.keys().copied().collect();
    bcols.sort_unstable();
    for &(i, j) in &rows {
        match (i, j) {
            (Some(i), Some(j)) => {
                if moved.contains(&(i, j)) {
                    item.rows.push(RowChange {
                        kind: RowKind::Moved,
                        base: Some(i + 1),
                        other: Some(j + 1),
                        text: row_text(&bg, i),
                    });
                }
                for &bc in &bcols {
                    let oc = cols[&bc];
                    let (a, b) = (bg.origin(i, bc - 1), og.origin(j, oc - 1));
                    if a.is_none() && b.is_none() {
                        continue;
                    }
                    let (at, bt_) = (a.unwrap_or_default(), b.unwrap_or_default());
                    if let Some((kind, d)) = cell_change(at, bt_) {
                        item.cells.push(CellChange {
                            kind,
                            base: format!("R{}C{bc}", i + 1),
                            other: format!("R{}C{oc}", j + 1),
                            row_label: row_label(&bg, i),
                            column: col_header(&bg, bc - 1),
                            base_text: at.to_owned(),
                            other_text: bt_.to_owned(),
                            rate: d.as_ref().and_then(|_| rate(at, bt_)),
                            delta: d,
                        });
                        changed.push(((i + 1, bc), (j + 1, oc)));
                    }
                }
            }
            (Some(i), None) => {
                item.rows.push(RowChange {
                    kind: RowKind::OnlyBase,
                    base: Some(i + 1),
                    other: None,
                    text: row_text(&bg, i),
                });
            }
            (None, Some(j)) => {
                item.rows.push(RowChange {
                    kind: RowKind::OnlyOther,
                    base: None,
                    other: Some(j + 1),
                    text: row_text(&og, j),
                });
            }
            (None, None) => {}
        }
    }
    item.alignment = Some(TableAlignment { rows, moved, cols, changed });
}

// ---------------------------------------------------------------------------
// text comparison

/// Words with the whitespace that follows each, so a rendering keeps layout.
pub fn words(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut word = String::new();
    let mut space = String::new();
    for ch in text.chars() {
        if ch.is_whitespace() {
            space.push(ch);
        } else {
            if !space.is_empty() {
                out.push((std::mem::take(&mut word), std::mem::take(&mut space)));
            }
            word.push(ch);
        }
    }
    if !word.is_empty() || !space.is_empty() {
        out.push((word, space));
    }
    out
}

fn text_fragments(base: &str, other: &str) -> Vec<Fragment> {
    let (a, b): (Vec<String>, Vec<String>) =
        (words(base).into_iter().map(|w| w.0).collect(), words(other).into_iter().map(|w| w.0).collect());
    let mut out = Vec::new();
    for (tag, i1, i2, j1, j2) in Matcher::new(&a, &b).opcodes() {
        if tag == Tag::Equal {
            continue;
        }
        let (x, y) = (a[i1..i2].join(" "), b[j1..j2].join(" "));
        if compact(&x) != compact(&y) {
            out.push(Fragment { base: x, other: y });
        }
    }
    out
}

// ---------------------------------------------------------------------------
// alignment

struct Features {
    /// Characters of content: tiny units such as a "(단위:천원)" table pair weakly.
    size: usize,
    cells: HashMap<String, usize>,
    total: usize,
    head: String,
    ncols: usize,
    grams: HashSet<(char, char, char)>,
    key: String,
}

fn features(doc: &Doc, u: &Unit) -> Features {
    if let Some(index) = u.table {
        let t = &doc.tables[index - 1];
        let mut cells: HashMap<String, usize> = HashMap::new();
        let mut all = Vec::new();
        for c in &t.cells {
            let k = compact(&own_text(&doc.tree, c.node));
            all.push(k.clone());
            if !k.is_empty() {
                *cells.entry(k).or_default() += 1;
            }
        }
        let head = t
            .cells
            .iter()
            .filter(|c| c.row == 1)
            .map(|c| compact(&own_text(&doc.tree, c.node)))
            .collect::<Vec<_>>()
            .join("|");
        let total = cells.values().sum();
        let size = all.iter().map(|k| k.chars().count()).sum();
        Features {
            size,
            cells,
            total,
            head,
            ncols: t.ncols(),
            grams: HashSet::new(),
            key: format!("T\u{1f}{}", all.join("\u{1f}")),
        }
    } else {
        Features {
            size: compact(&u.text).chars().count(),
            cells: HashMap::new(),
            total: 0,
            head: String::new(),
            ncols: 0,
            grams: trigrams(&u.text),
            key: format!("P\u{1f}{}", compact(&u.text)),
        }
    }
}

fn similarity(a: &Features, ua: &Unit, b: &Features, ub: &Unit) -> f64 {
    match (ua.table, ub.table) {
        (Some(_), Some(_)) => {
            let inter: usize = a.cells.iter().map(|(k, &n)| n.min(*b.cells.get(k).unwrap_or(&0))).sum();
            let mut s = inter as f64 / a.total.max(b.total).max(1) as f64;
            if a.ncols == b.ncols {
                s += 0.05;
            }
            if !a.head.is_empty() && a.head == b.head {
                s += 0.1;
            }
            s
        }
        (None, None) => {
            let inter = a.grams.intersection(&b.grams).count();
            let union = a.grams.len() + b.grams.len() - inter;
            let jaccard = inter as f64 / union.max(1) as f64;
            // A heading one side keeps apart and the other joins to the next
            // paragraph: the shorter text lies almost wholly inside the longer.
            let shorter = a.grams.len().min(b.grams.len());
            let contained = if shorter >= 4 { 0.8 * inter as f64 / shorter as f64 } else { 0.0 };
            jaccard.max(contained)
        }
        _ => 0.0,
    }
}

/// Above this many candidate pairs in one changed region, the region is
/// paired by position within each kind instead of by similarity.
const MAX_REGION_WORK: usize = 2_000_000;
const MIN_SIMILARITY: f64 = 0.3;
/// Units with fewer content characters never anchor the alignment on their own.
const MIN_ANCHOR_SIZE: usize = 15;

fn align_region(
    fa: &[Features],
    ua: &[Unit],
    fb: &[Features],
    ub: &[Unit],
    out: &mut Vec<(Option<usize>, Option<usize>)>,
    oa: usize,
    ob: usize,
) {
    let (m, n) = (ua.len(), ub.len());
    if m * n > MAX_REGION_WORK {
        out.extend((0..m).map(|i| (Some(oa + i), None)));
        out.extend((0..n).map(|j| (None, Some(ob + j))));
        return;
    }
    // Similarity gates a pairing; the score it adds is weighted by how much
    // content the two units carry, so boilerplate never outranks a heading.
    let mut sim = vec![vec![0.0f64; n]; m];
    let mut gain = vec![vec![0.0f64; n]; m];
    for i in 0..m {
        for j in 0..n {
            sim[i][j] = similarity(&fa[i], &ua[i], &fb[j], &ub[j]);
            let size = fa[i].size.min(fb[j].size) as f64;
            gain[i][j] = sim[i][j] * (size / 30.0).clamp(0.2, 1.0);
        }
    }
    let mut score = vec![vec![0.0f64; n + 1]; m + 1];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            let mut best = score[i + 1][j].max(score[i][j + 1]);
            if sim[i][j] >= MIN_SIMILARITY {
                best = best.max(score[i + 1][j + 1] + gain[i][j]);
            }
            score[i][j] = best;
        }
    }
    let (mut i, mut j) = (0, 0);
    #[allow(clippy::float_cmp)] // retraces the exact choices the table recorded
    while i < m || j < n {
        if i < m && j < n && sim[i][j] >= MIN_SIMILARITY && score[i][j] == score[i + 1][j + 1] + gain[i][j] {
            out.push((Some(oa + i), Some(ob + j)));
            i += 1;
            j += 1;
        } else if i < m && (j == n || score[i][j] == score[i + 1][j]) {
            out.push((Some(oa + i), None));
            i += 1;
        } else {
            out.push((None, Some(ob + j)));
            j += 1;
        }
    }
}

/// Least similarity for pairing tables the alignment left one-sided.
const MOVED_SIMILARITY: f64 = 0.6;

/// Pair tables that moved past an anchor. Order-preserving alignment cannot
/// pair `[A, B]` with `[B', A]`: A anchors, and B and B' fall into different
/// regions. Pair such one-sided tables by similarity across the whole
/// document; the pair takes the base table's place. Returns the base units
/// paired this way.
fn pair_moved_tables(
    fa: &[Features],
    ua: &[Unit],
    fb: &[Features],
    ub: &[Unit],
    pairs: &mut Vec<(Option<usize>, Option<usize>)>,
) -> HashSet<usize> {
    let lefts: Vec<usize> = (0..pairs.len())
        .filter(|&k| matches!(pairs[k], (Some(i), None) if ua[i].table.is_some() && fa[i].size >= MIN_ANCHOR_SIZE))
        .collect();
    let rights: Vec<usize> = (0..pairs.len())
        .filter(|&k| matches!(pairs[k], (None, Some(j)) if ub[j].table.is_some() && fb[j].size >= MIN_ANCHOR_SIZE))
        .collect();
    let mut moved = HashSet::new();
    if lefts.is_empty() || rights.is_empty() || lefts.len() * rights.len() > MAX_PAIRING_WORK {
        return moved;
    }
    let mut cand: Vec<(f64, usize, usize)> = Vec::new();
    for &l in &lefts {
        let i = pairs[l].0.expect("left entry");
        for &r in &rights {
            let j = pairs[r].1.expect("right entry");
            let sim = similarity(&fa[i], &ua[i], &fb[j], &ub[j]);
            if sim >= MOVED_SIMILARITY {
                cand.push((sim, l, r));
            }
        }
    }
    cand.sort_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)).then(x.2.cmp(&y.2)));
    let (mut used_l, mut used_r) = (HashSet::new(), HashSet::new());
    for (_, l, r) in cand {
        if used_l.contains(&l) || used_r.contains(&r) {
            continue;
        }
        used_l.insert(l);
        used_r.insert(r);
        pairs[l].1 = pairs[r].1;
        moved.insert(pairs[l].0.expect("left entry"));
    }
    let mut k = 0;
    pairs.retain(|_| {
        k += 1;
        !used_r.contains(&(k - 1))
    });
    moved
}

fn location(doc: &Doc, u: &Unit) -> Location {
    let label = match u.table {
        Some(index) => {
            let t = &doc.tables[index - 1];
            t.cells.iter().map(|c| collapse(&own_text(&doc.tree, c.node))).find(|s| !s.is_empty()).unwrap_or_default()
        }
        None => collapse(&u.text),
    };
    Location { table: u.table, line: u.line, tag: u.tag.clone(), label: prefix(&label, 80) }
}

fn side(file: &str, doc: &Doc, units: &[Unit]) -> Side {
    let head = header_info(doc);
    Side {
        file: file.to_owned(),
        document: head.document_name,
        type_code: head.document_code,
        tables: doc.tables.len(),
        text_blocks: units.iter().filter(|u| u.table.is_none()).count(),
    }
}

/// Compare `other` against `base`. Every aligned or unmatched table and text
/// block becomes one item, in document order.
pub fn compare(base_file: &str, base: &Doc, other_file: &str, other: &Doc) -> Comparison {
    let (ua, ub) = (units(base), units(other));
    let fa: Vec<Features> = ua.iter().map(|u| features(base, u)).collect();
    let fb: Vec<Features> = ub.iter().map(|u| features(other, u)).collect();
    // Identical units anchor the alignment, except tiny ones ("(단위:천원)",
    // "<당분기>") that repeat everywhere: those are left to the weighted pass.
    let anchor = |side: char, f: &[Features]| -> Vec<String> {
        f.iter()
            .enumerate()
            .map(|(k, x)| if x.size < MIN_ANCHOR_SIZE { format!("{side}{k}\u{1e}") } else { x.key.clone() })
            .collect()
    };
    let (ka, kb) = (anchor('a', &fa), anchor('b', &fb));
    let mut pairs = Vec::new();
    for (tag, i1, i2, j1, j2) in Matcher::new(&ka, &kb).opcodes() {
        if tag == Tag::Equal {
            pairs.extend((0..i2 - i1).map(|k| (Some(i1 + k), Some(j1 + k))));
        } else {
            align_region(&fa[i1..i2], &ua[i1..i2], &fb[j1..j2], &ub[j1..j2], &mut pairs, i1, j1);
        }
    }
    let moved = pair_moved_tables(&fa, &ua, &fb, &ub, &mut pairs);
    let mut items = Vec::new();
    let mut summary = Summary::default();
    // Sections follow the base document; an item only the other side has is
    // listed under the base section it falls in, so headings never alternate.
    // A section none of whose items pair (a note the other side adds) is its own.
    // Sections are told apart by occurrence, a run of units under one heading,
    // since numbering restarts and the same heading can open two regions.
    let occurrence: Vec<usize> = ub
        .iter()
        .scan((0, None::<&str>), |(n, last), u| {
            if last.is_some_and(|l| l != u.section) {
                *n += 1;
            }
            *last = Some(u.section.as_str());
            Some(*n)
        })
        .collect();
    let paired: HashSet<usize> =
        pairs.iter().filter(|p| p.0.is_some()).filter_map(|p| Some(occurrence[p.1?])).collect();
    let mut base_section: Option<String> = None;
    for &(i, j) in &pairs {
        let (a, b) = (i.map(|i| &ua[i]), j.map(|j| &ub[j]));
        let u = a.or(b).expect("a pair has a side");
        let section = match (a, &base_section) {
            (Some(a), _) => {
                base_section = Some(a.section.clone());
                a.section.clone()
            }
            (None, Some(s)) if paired.contains(&occurrence[j.expect("side")]) => s.clone(),
            (None, _) => b.expect("side").section.clone(),
        };
        let mut item = Item {
            kind: if u.table.is_some() { "table" } else { "text" },
            status: Status::Same,
            section,
            base: a.map(|a| location(base, a)),
            other: b.map(|b| location(other, b)),
            cells: Vec::new(),
            rows: Vec::new(),
            columns: Vec::new(),
            text: None,
            moved: i.is_some_and(|i| moved.contains(&i)),
            alignment: None,
            base_node: a.map(|a| a.node),
            other_node: b.map(|b| b.node),
        };
        match (a, b) {
            (Some(a), Some(b)) => {
                if let (Some(ta), Some(tb)) = (a.table, b.table) {
                    compare_tables(base, &base.tables[ta - 1], other, &other.tables[tb - 1], &mut item);
                    if !item.cells.is_empty() || !item.rows.is_empty() || !item.columns.is_empty() {
                        item.status = Status::Changed;
                    }
                } else if compact(&a.text) != compact(&b.text) {
                    item.status = Status::Changed;
                    item.text = Some(TextChange {
                        base: a.text.clone(),
                        other: b.text.clone(),
                        fragments: text_fragments(&a.text, &b.text),
                    });
                }
            }
            (Some(_), None) => item.status = Status::OnlyBase,
            _ => item.status = Status::OnlyOther,
        }
        if item.moved {
            item.status = Status::Changed;
            summary.moved_tables += 1;
        }
        summary.items += 1;
        match item.status {
            Status::Same => summary.same += 1,
            Status::Changed => {
                summary.changed += 1;
                if item.kind == "table" {
                    summary.tables_changed += 1;
                } else {
                    summary.text_changed += 1;
                }
            }
            Status::OnlyBase => summary.only_base += 1,
            Status::OnlyOther => summary.only_other += 1,
        }
        for c in &item.cells {
            match c.kind {
                CellKind::Value => summary.value_changes += 1,
                CellKind::Text => summary.text_cell_changes += 1,
                CellKind::Format => summary.format_changes += 1,
            }
        }
        summary.row_changes += item.rows.len();
        summary.column_changes += item.columns.len();
        items.push(item);
    }
    Comparison { base: side(base_file, base, &ua), other: side(other_file, other, &ub), summary, items }
}

// ---------------------------------------------------------------------------
// text rendering

fn status_mark(s: Status) -> char {
    match s {
        Status::Same => '=',
        Status::Changed => '~',
        Status::OnlyBase => '-',
        Status::OnlyOther => '+',
    }
}

fn loc_label(l: Option<&Location>) -> String {
    match l {
        None => "·".into(),
        Some(l) => match l.table {
            Some(t) => format!("T{t}"),
            None => format!("L{}", l.line),
        },
    }
}

/// Compact listing: one line per item, then its cell, row, column, and wording changes.
pub fn render_text(c: &Comparison, items: &[&Item]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# base: {} ({} tables)", c.base.file, c.base.tables);
    let _ = writeln!(out, "# other: {} ({} tables)", c.other.file, c.other.tables);
    let s = &c.summary;
    let _ = writeln!(
        out,
        "# {} items: {} same, {} changed, {} only in base, {} only in other; {} value, {} text, {} format cell change(s), {} row change(s), {} moved table(s)",
        s.items,
        s.same,
        s.changed,
        s.only_base,
        s.only_other,
        s.value_changes,
        s.text_cell_changes,
        s.format_changes,
        s.row_changes,
        s.moved_tables
    );
    let mut section = None;
    for item in items {
        if section != Some(&item.section) {
            let _ = writeln!(out, "\n[{}]", item.section);
            section = Some(&item.section);
        }
        let label = item.base.as_ref().or(item.other.as_ref()).map(|l| l.label.clone()).unwrap_or_default();
        let _ = writeln!(
            out,
            "{} {} <-> {}{}  {}",
            status_mark(item.status),
            loc_label(item.base.as_ref()),
            loc_label(item.other.as_ref()),
            if item.moved { " (moved)" } else { "" },
            prefix(&label, 60)
        );
        for col in &item.columns {
            let (side, n) = match col.kind {
                RowKind::OnlyBase => ("base", col.base),
                _ => ("other", col.other),
            };
            let _ = writeln!(out, "    column only in {side}: C{} {:?}", n.unwrap_or(0), col.header);
        }
        for row in &item.rows {
            let line = match row.kind {
                RowKind::OnlyBase => format!("- base R{} {:?}", row.base.unwrap_or(0), row.text),
                RowKind::OnlyOther => format!("+ other R{} {:?}", row.other.unwrap_or(0), row.text),
                RowKind::Moved => {
                    format!("~ moved R{} -> R{} {:?}", row.base.unwrap_or(0), row.other.unwrap_or(0), row.text)
                }
            };
            let _ = writeln!(out, "    {line}");
        }
        for cell in &item.cells {
            let mut d = cell.delta.as_ref().map(|d| format!("  Δ {d}")).unwrap_or_default();
            if let Some(r) = &cell.rate {
                let _ = write!(d, " ({r})");
            }
            let kind = match cell.kind {
                CellKind::Value => "",
                CellKind::Format => " [format]",
                CellKind::Text => " [text]",
            };
            let _ = writeln!(
                out,
                "    {} -> {} {} / {}: {:?} -> {:?}{d}{kind}",
                cell.base,
                cell.other,
                cell.row_label,
                cell.column,
                collapse(&cell.base_text),
                collapse(&cell.other_text)
            );
        }
        if let Some(t) = &item.text {
            for f in t.fragments.iter().take(20) {
                let _ = writeln!(out, "    base {:?} -> other {:?}", f.base, f.other);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_headings_skip_subsections() {
        assert_eq!(note_heading("12. 종속기업투자\n(1) 내역"), Some((12, "종속기업투자".into())));
        assert_eq!(note_heading("⏎3.1. 회사가 신규"), None);
        assert_eq!(note_heading("3.1. 회사가 신규"), None);
        assert_eq!(note_heading("(1) 일반"), None);
        assert_eq!(note_heading("24. 법인세비용(수익)"), Some((24, "법인세비용".into())));
    }

    #[test]
    fn keys_ignore_markers_and_company_forms() {
        assert_eq!(match_key("주식회사 가나다테크(*2)"), match_key("㈜가나다테크(*1)"));
        assert_eq!(match_key("합병차손(*1)"), "합병차손");
        assert_ne!(match_key("제14회차"), match_key("제15회차"));
    }

    #[test]
    fn numbers_and_deltas() {
        assert_eq!(delta("1,000", "(500)"), Some("-1,500".into()));
        assert_eq!(delta("-", "1,234,567,890"), Some("+1,234,567,890".into()));
        assert_eq!(delta("12.34%", "20%"), Some("+7.66%p".into()));
        assert_eq!(delta("△1,000", "-1,000"), Some("0".into()));
        assert_eq!(delta("가", "1"), None);
        assert_eq!(delta("−200", "(150)"), Some("+50".into()));
        // Different units have no difference; nil takes the other side's.
        assert_eq!(delta("12%", "13"), None);
        assert_eq!(delta("-", "1.5%"), Some("+1.5%p".into()));
        assert_eq!(delta("5", "0%"), None);
        assert_eq!(delta("0%", "5"), None);
        assert_eq!(cell_change("5", "0%"), Some((CellKind::Value, None)));
        assert_eq!(cell_change("1,000", "1000").map(|c| c.0), Some(CellKind::Format));
        assert_eq!(cell_change("-", "").map(|c| c.0), Some(CellKind::Format));
        assert_eq!(cell_change("−", "-").map(|c| c.0), Some(CellKind::Format));
        assert_eq!(cell_change("-", "0.00%").map(|c| c.0), Some(CellKind::Format));
        assert_eq!(cell_change("12%", "12"), Some((CellKind::Value, None)));
        assert_eq!(cell_change("1,000", "1,001").map(|c| c.0), Some(CellKind::Value));
        assert_eq!(cell_change("㈜가나다테크(*1)", "주식회사 가나다테크(*2)").map(|c| c.0), Some(CellKind::Format));
    }

    #[test]
    fn rates_are_over_the_base_magnitude() {
        let r = |a, b| rate(a, b).unwrap_or_default();
        assert_eq!(r("1,234,000", "1,299,433"), "+5.3%");
        assert_eq!(r("(200)", "△150"), "+25.0%");
        assert_eq!(r("81", "941"), "+1,061.7%");
        // A small change keeps two significant digits instead of reading as 0.0%.
        assert_eq!(r("1,000,000", "1,000,400"), "+0.040%");
        for (a, b) in [
            ("-", "100"),
            ("0", "5"),
            ("5", "0%"),
            ("-", "5%"),
            ("2024", "2025"),
            ("12%", "13"),
            ("1,000", "1000"),
            ("가", "1"),
        ] {
            assert_eq!(rate(a, b), None, "{a} → {b}");
        }
        assert_eq!(r("2,024", "2,100"), "+3.8%");
    }

    #[test]
    fn key_pairing_keeps_order_and_fuzzy_matches() {
        let k = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let p = pair_keys(&k(&["a", "현금및현금성자산", "c"]), &k(&["a", "현금및현금성자산(주1)", "x", "c"]));
        assert_eq!(p, vec![(Some(0), Some(0)), (Some(1), Some(1)), (None, Some(2)), (Some(2), Some(3))]);
    }

    #[test]
    fn words_keep_spacing() {
        assert_eq!(
            words("가 나\n다"),
            vec![("가".into(), " ".into()), ("나".into(), "\n".into()), ("다".into(), String::new())]
        );
    }
}
