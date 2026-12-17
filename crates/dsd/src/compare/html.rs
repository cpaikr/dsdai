//! The side-by-side HTML report: one self-contained file, no external resources.
//!
//! Two panes, one per document, rendered at DART's own sizes (column widths, row
//! heights, USERMARK fonts) and aligned item by item: each item is one block in
//! each pane, and inside a table pair a row only one side has leaves a gap on the
//! other. The page script evens out row and block heights, so the panes scroll
//! together line for line.
//!
//! Every change the comparison lists (a cell, a row, a column, a paragraph, a
//! table) gets one number in document order. Its elements on both sides carry
//! that number in `data-d`, and the embedded JSON holds what its card says. The
//! page script numbers the changes it shows, tags them, steps through them, and
//! searches both documents; the look is in `DESIGN.md`. The report adds no
//! comparison logic of its own.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

use serde::Serialize;

use super::{
    CellChange, CellKind, Comparison, Item, Location, RowKind, Status, TableAlignment, is_year, own_text, parse_number,
    words,
};
use crate::difflib::{Matcher, Tag};
use crate::doc::{Cell, Doc, Table, is_scaffold};
use crate::text::compact;
use crate::xml::NodeId;

const STYLE: &str = include_str!("html/report.css");
const SCRIPT: &str = include_str!("html/report.js");

fn esc(text: &str) -> String {
    let mut s = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => s.push_str("&amp;"),
            '<' => s.push_str("&lt;"),
            '>' => s.push_str("&gt;"),
            '"' => s.push_str("&quot;"),
            '\'' => s.push_str("&#39;"),
            _ => s.push(ch),
        }
    }
    s
}

fn esc_lines(text: &str) -> String {
    esc(text).replace('\n', "<br>")
}

const BATANG: &str = "Batang,'바탕',AppleMyungjo,serif";
const GULIM: &str = "Gulim,'굴림',AppleGothic,sans-serif";

fn hex6(s: &str) -> Option<&str> {
    (s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit())).then_some(s)
}

/// CSS for a `USERMARK` (see the format reference): `F-n` size in points,
/// `F-BTn`/`F-GLn` family and size, `B`/`!B` weight, `0X…` text and `BC0X…`
/// background color, `A-L`/`A-C`/`A-R` alignment. Unknown tokens are ignored and
/// every value is validated, so the result is safe inside a style attribute.
fn usermark_css(mark: &str) -> String {
    let mut s = String::new();
    for t in mark.split_whitespace() {
        if let Some(rest) = t.strip_prefix("BC0X") {
            if let Some(hex) = hex6(rest) {
                let _ = write!(s, "background-color:#{hex};");
            }
        } else if let Some(rest) = t.strip_prefix("0X") {
            if let Some(hex) = hex6(rest) {
                let _ = write!(s, "color:#{hex};");
            }
        } else if let Some(rest) = t.strip_prefix("F-") {
            let (family, size) = if let Some(n) = rest.strip_prefix("BT") {
                (Some(BATANG), n)
            } else if let Some(n) = rest.strip_prefix("GL") {
                (Some(GULIM), n)
            } else {
                (None, rest)
            };
            if let Some(f) = family {
                let _ = write!(s, "font-family:{f};");
            }
            if let Ok(n) = size.parse::<u32>()
                && (6..=48).contains(&n)
            {
                let _ = write!(s, "font-size:{n}pt;");
            }
        } else {
            s.push_str(match t {
                "B" => "font-weight:700;",
                "!B" => "font-weight:400;",
                "A-L" => "text-align:left;",
                "A-C" => "text-align:center;",
                "A-R" => "text-align:right;",
                _ => "",
            });
        }
    }
    s
}

/// The node's own `USERMARK`, or else that of the `SPAN` or `P` holding most
/// of its text, outside nested tables. Rendering uses one style per block or
/// cell, so a minor inline run does not restyle the whole block.
fn effective_mark(doc: &Doc, node: NodeId) -> Option<&str> {
    fn walk<'d>(doc: &'d Doc, node: NodeId, best: &mut Option<(&'d str, usize)>) {
        for &child in doc.tree.children(node) {
            let tag = doc.tree.tag(child);
            if tag == "TABLE" || is_scaffold(tag) {
                continue;
            }
            match doc.attr(child, "USERMARK").filter(|m| !m.trim().is_empty()) {
                Some(m) if tag == "SPAN" || tag == "P" => {
                    let len = own_text(&doc.tree, child).chars().count();
                    if best.is_none_or(|b| len > b.1) {
                        *best = Some((m, len));
                    }
                }
                _ => walk(doc, child, best),
            }
        }
    }
    if let Some(m) = doc.attr(node, "USERMARK").filter(|m| !m.trim().is_empty()) {
        return Some(m);
    }
    let mut best = None;
    walk(doc, node, &mut best);
    let total = own_text(&doc.tree, node).chars().count();
    best.filter(|&(_, len)| len * 2 > total).map(|(m, _)| m)
}

/// Block or cell style: its effective `USERMARK`, then explicit `ALIGN`/`VALIGN`.
fn node_css(doc: &Doc, node: NodeId) -> String {
    let mut style = effective_mark(doc, node).map(usermark_css).unwrap_or_default();
    if let Some(a) = doc.attr(node, "ALIGN") {
        let a = a.to_ascii_lowercase();
        if ["left", "right", "center", "justify"].contains(&a.as_str()) {
            let _ = write!(style, "text-align:{a};");
        }
    }
    if let Some(v) = doc.attr(node, "VALIGN") {
        let v = v.to_ascii_lowercase();
        if ["top", "middle", "bottom"].contains(&v.as_str()) {
            let _ = write!(style, "vertical-align:{v};");
        }
    }
    style
}

/// A positive pixel size attribute, bounded so a corrupt value cannot blow up the layout.
fn px(doc: &Doc, node: NodeId, name: &str) -> Option<i64> {
    doc.attr(node, name).and_then(crate::doc::attr_int).filter(|v| (1..=10_000).contains(v))
}

// ---------------------------------------------------------------------------
// two texts as one

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Mark {
    Same,
    Old,
    New,
}

/// A stretch of two compared texts. `Same` stretches keep both sides' spelling,
/// since their whitespace may differ; `Old` and `New` fill one side only.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Part {
    mark: Mark,
    base: String,
    other: String,
}

/// Replaced words that keep at least this share of the shorter side's characters are
/// marked character by character ("재고" → "재고(주9)"); below it they are rewrites,
/// and scattered character marks would only add noise.
const CHAR_MARK_SHARE: f64 = 0.5;

/// Character pairs (base × other length) a replaced run may cost to align; longer
/// runs keep whole-word marks, since alignment is quadratic in the worst case.
const CHAR_MARK_BUDGET: usize = 250_000;

fn push(parts: &mut Vec<Part>, mark: Mark, base: &str, other: &str) {
    if base.is_empty() && other.is_empty() {
        return;
    }
    if let Some(last) = parts.last_mut().filter(|p| p.mark == mark) {
        last.base.push_str(base);
        last.other.push_str(other);
    } else {
        parts.push(Part { mark, base: base.into(), other: other.into() });
    }
}

/// Signs a figure can carry in prose (`−100`, `△1,000`).
const SIGNS: [char; 5] = ['-', '−', '－', '△', '▲'];

/// A text's characters, with each figure (`1,234.5`, `−100`) as one token: marking
/// the digits two amounts happen not to share would say nothing. A sign joins the
/// figure it leads, but not after a digit, where it joins two (`2024-2025`).
fn tokens(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    let mut prev = None::<char>;
    while let Some(first) = rest.chars().next() {
        let mut end = first.len_utf8();
        let sign = SIGNS.contains(&first)
            && !prev.is_some_and(|c| c.is_ascii_digit())
            && rest[end..].starts_with(|c: char| c.is_ascii_digit());
        if sign || first.is_ascii_digit() {
            let start = if sign { end } else { 0 };
            let run = rest[start..]
                .find(|c: char| !(c.is_ascii_digit() || c == ',' || c == '.'))
                .map_or(rest.len(), |n| start + n);
            // A sentence's own comma or period is not part of its last figure.
            end = rest[..run].trim_end_matches([',', '.']).len();
        }
        let (token, after) = rest.split_at(end);
        prev = token.chars().next_back();
        out.push(token);
        rest = after;
    }
    out
}

/// A token [`tokens`] made of a figure.
fn is_figure(token: &str) -> bool {
    token.trim_start_matches(SIGNS).starts_with(|c: char| c.is_ascii_digit())
}

/// Both texts woven into one. Words pair first; a replaced run of words is then
/// narrowed to the characters that differ, since Korean attaches particles and
/// note references without a space. Leaving out `New` gives `base` back, leaving
/// out `Old` gives `other`.
fn weave(base: &str, other: &str) -> Vec<Part> {
    let (a, b) = (words(base), words(other));
    let (ka, kb): (Vec<&str>, Vec<&str>) =
        (a.iter().map(|w| w.0.as_str()).collect(), b.iter().map(|w| w.0.as_str()).collect());
    let flat = |ws: &[(String, String)]| ws.iter().flat_map(|(w, s)| [w.as_str(), s.as_str()]).collect::<String>();
    let mut parts = Vec::new();
    for (tag, i1, i2, j1, j2) in Matcher::new(&ka, &kb).opcodes() {
        let (x, y) = (flat(&a[i1..i2]), flat(&b[j1..j2]));
        if tag == Tag::Equal {
            push(&mut parts, Mark::Same, &x, &y);
            continue;
        }
        let (cx, cy) = (tokens(&x), tokens(&y));
        if tag == Tag::Replace && cx.len().saturating_mul(cy.len()) <= CHAR_MARK_BUDGET {
            let ops = Matcher::new(&cx, &cy).opcodes();
            // Figures aside: a replaced amount does not make its words a rewrite.
            let size = |t: &[&str]| t.iter().filter(|t| !is_figure(t)).count();
            let kept: usize = ops.iter().filter(|o| o.0 == Tag::Equal).map(|o| size(&cx[o.1..o.2])).sum();
            if kept as f64 >= CHAR_MARK_SHARE * size(&cx).min(size(&cy)).max(1) as f64 {
                for (tag, i1, i2, j1, j2) in ops {
                    let (x, y) = (cx[i1..i2].concat(), cy[j1..j2].concat());
                    if tag == Tag::Equal {
                        push(&mut parts, Mark::Same, &x, &y);
                    } else {
                        push(&mut parts, Mark::Old, &x, "");
                        push(&mut parts, Mark::New, "", &y);
                    }
                }
                continue;
            }
        }
        push(&mut parts, Mark::Old, &x, "");
        push(&mut parts, Mark::New, "", &y);
    }
    parts
}

/// One side of woven texts: `<del>` on the base side, `<ins>` on the other.
/// Whitespace around a change stays outside its mark.
fn render_parts(parts: &[Part], base_side: bool) -> String {
    let (own, tag) = if base_side { (Mark::Old, "del") } else { (Mark::New, "ins") };
    let mut out = String::new();
    for p in parts {
        let text = if base_side { &p.base } else { &p.other };
        let core = text.trim();
        if p.mark != own || core.is_empty() {
            out.push_str(&esc_lines(text));
            continue;
        }
        let lead = text.len() - text.trim_start().len();
        let (before, after) = (&text[..lead], &text[lead + core.len()..]);
        let _ = write!(out, "{}<{tag}>{}</{tag}>{}", esc_lines(before), esc_lines(core), esc_lines(after));
    }
    out
}

/// How much of an unchanged stretch the card keeps next to a change, in
/// characters, and the least it must hide for folding to be worth it.
const FOLD_CONTEXT: usize = 24;
const FOLD_MIN_HIDDEN: usize = 16;

/// Woven texts for the card: the page shows them whole, so long unchanged
/// stretches are cut to what stands next to a change.
fn folded(parts: &[Part]) -> Vec<(Mark, String)> {
    let last = parts.len().saturating_sub(1);
    let fold = |k: usize, text: &str| {
        let chars: Vec<char> = text.chars().collect();
        let head = if k == 0 { 0 } else { FOLD_CONTEXT };
        let tail = if k == last { 0 } else { FOLD_CONTEXT };
        if chars.len() < head + tail + FOLD_MIN_HIDDEN {
            return text.to_owned();
        }
        chars[..head].iter().chain(&[' ', '…', ' ']).chain(&chars[chars.len() - tail..]).collect()
    };
    parts
        .iter()
        .enumerate()
        .map(|(k, p)| match p.mark {
            Mark::Same => (p.mark, fold(k, &p.other)),
            Mark::Old => (p.mark, p.base.clone()),
            Mark::New => (p.mark, p.other.clone()),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// changes

/// One numbered change as its card describes it.
#[derive(Debug, Default, Serialize)]
struct Change {
    /// `changed`, `added`, `removed`, or `moved`: its color and shape.
    s: &'static str,
    kind: &'static str,
    /// What it is called in the document: "매출채권 / 제 5 기".
    at: String,
    /// Where it is in `dsd`'s own coordinates, so a reader can quote it.
    place: String,
    /// The index of its section in the list.
    sec: usize,
    /// The same content written differently; the 표기 toggle hides it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    fmt: bool,
    /// Both values, when they are short enough for one line.
    #[serde(skip_serializing_if = "Option::is_none")]
    old: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    new: Option<String>,
    /// Both texts woven into one, when they are longer.
    #[serde(skip_serializing_if = "Option::is_none")]
    parts: Option<Vec<(Mark, String)>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dif: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rate: Option<String>,
}

/// Texts up to this many characters read as "old → new" on one line.
const SHORT: usize = 24;

impl Change {
    fn new(s: &'static str, kind: &'static str, at: String, place: String, sec: usize) -> Self {
        Self { s, kind, at, place, sec, ..Self::default() }
    }

    /// The tone it is drawn and counted in: its status, or `fmt` for a 표기
    /// difference, so a respelling never reads as an edit.
    fn tone(&self) -> &'static str {
        if self.fmt { "fmt" } else { self.s }
    }

    fn set_texts(&mut self, base: &str, other: &str, parts: &[Part]) {
        let short = |t: &str| t.chars().count() <= SHORT && !t.contains('\n');
        let (a, b) = (base.trim(), other.trim());
        if short(a) && short(b) {
            (self.old, self.new) = (Some(a.to_owned()), Some(b.to_owned()));
        } else {
            self.parts = Some(folded(parts));
        }
    }
}

fn loc(l: Option<&Location>) -> String {
    match l {
        None => String::new(),
        Some(l) => l.table.map_or_else(|| format!("L{}", l.line), |t| format!("T{t}")),
    }
}

/// "T3 R5C2 → T3 R6C2", or one place when both sides agree.
fn places(base: &str, other: &str) -> String {
    if base == other { base.to_owned() } else { format!("{base} → {other}") }
}

struct CellMark {
    d: usize,
    class: String,
    /// The cell's text with its changed characters marked; `None` for numbers.
    body: Option<String>,
}

/// The numbers of one table pair's changes, by 1-based position on one side.
#[derive(Default)]
struct SideMarks {
    cells: HashMap<(usize, usize), CellMark>,
    rows: HashMap<usize, (usize, &'static str)>,
    cols: HashMap<usize, (usize, &'static str)>,
}

/// What one item's changes are numbered, and where they sit.
#[derive(Default)]
struct ItemMarks {
    /// The change the whole block is: a paragraph, a one-sided item, or a moved table.
    block: Option<usize>,
    /// A changed paragraph's text on each side, its changes marked.
    text: [Option<String>; 2],
    sides: [SideMarks; 2],
    /// Aligned rows in display order; see [`display_rows`].
    rows: Vec<(Option<usize>, Option<usize>)>,
}

/// Aligned 0-based rows in the order both panes show them. A moved row stays where
/// each document has it, so it stands against a gap in both places.
fn display_rows(al: &TableAlignment) -> Vec<(Option<usize>, Option<usize>)> {
    let anchors = al.rows.iter().filter_map(|&(i, j)| Some((i?, j?))).filter(|p| !al.moved.contains(p));
    let base_rows = al.rows.iter().filter(|p| p.0.is_some()).count();
    let other_rows = al.rows.iter().filter(|p| p.1.is_some()).count();
    let (mut b, mut o) = (0, 0);
    let mut out = Vec::new();
    for (i, j) in anchors.chain([(base_rows, other_rows)]) {
        out.extend((b..i).map(|r| (Some(r), None)));
        out.extend((o..j).map(|r| (None, Some(r))));
        if i < base_rows {
            out.push((Some(i), Some(j)));
        }
        (b, o) = (i + 1, j + 1);
    }
    out
}

/// Numbers one changed cell and marks it on both sides.
fn mark_cell(c: &CellChange, tables: [&str; 2], sec: usize, changes: &mut Vec<Change>) -> [CellMark; 2] {
    let empty = [&c.base_text, &c.other_text].map(|t| compact(t).is_empty());
    let number = [&c.base_text, &c.other_text].map(|t| parse_number(t).is_some());
    let numeric = (number[0] || empty[0]) && (number[1] || empty[1]);
    let (kind, cue) = match c.kind {
        CellKind::Format => ("표기", "fmt"),
        _ if numeric => ("숫자", "v"),
        _ => ("문구", "t"),
    };
    let status = match c.kind {
        CellKind::Format => "changed",
        _ if empty[0] => "added",
        _ if empty[1] => "removed",
        _ => "changed",
    };
    let at: Vec<&str> = [c.row_label.as_str(), c.column.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
    let place = places(&format!("{} {}", tables[0], c.base), &format!("{} {}", tables[1], c.other));
    let mut change = Change::new(status, kind, at.join(" / "), place, sec);
    change.fmt = c.kind == CellKind::Format;
    if c.kind == CellKind::Value && !(is_year(&c.base_text) && is_year(&c.other_text)) {
        change.dif.clone_from(&c.delta);
        change.rate.clone_from(&c.rate);
    }
    let parts = weave(&c.base_text, &c.other_text);
    change.set_texts(&c.base_text, &c.other_text, &parts);
    let d = changes.len();
    changes.push(change);
    // Numbers keep a whole-cell mark: marking digits of two different amounts
    // would scatter highlights that mean nothing.
    [true, false].map(|base_side| CellMark {
        d,
        class: format!("d {status} {cue}"),
        body: (!numeric).then(|| render_parts(&parts, base_side)),
    })
}

fn mark_table(item: &Item, al: &TableAlignment, sec: usize, changes: &mut Vec<Change>, m: &mut ItemMarks) {
    let (tb, to) = (loc(item.base.as_ref()), loc(item.other.as_ref()));
    for c in &item.columns {
        let (status, side, n, table) = match c.kind {
            RowKind::OnlyBase => ("removed", 0, c.base, &tb),
            _ => ("added", 1, c.other, &to),
        };
        let Some(n) = n else { continue };
        m.sides[side].cols.insert(n, (changes.len(), status));
        changes.push(Change::new(status, "열", c.header.clone(), format!("{table} C{n}"), sec));
    }
    m.rows = display_rows(al);
    let moved_to: HashMap<usize, usize> = al.moved.iter().copied().collect();
    let moved_from: HashSet<usize> = al.moved.iter().map(|p| p.1).collect();
    let texts: HashMap<(Option<usize>, Option<usize>), &str> =
        item.rows.iter().map(|r| ((r.base, r.other), r.text.as_str())).collect();
    // `al.changed` runs in step with `item.cells`.
    let mut cells: HashMap<usize, Vec<usize>> = HashMap::new();
    for (k, &((row, _), _)) in al.changed.iter().enumerate() {
        cells.entry(row).or_default().push(k);
    }
    for &row in &m.rows {
        let (pair, change) = match row {
            (Some(i), Some(j)) => ((Some(i + 1), Some(j + 1)), None),
            (Some(i), None) => match moved_to.get(&i) {
                Some(j) => {
                    let place = places(&format!("{tb} R{}", i + 1), &format!("{to} R{}", j + 1));
                    ((Some(i + 1), Some(j + 1)), Some(("moved", place)))
                }
                None => ((Some(i + 1), None), Some(("removed", format!("{tb} R{}", i + 1)))),
            },
            // The base side of a moved row has numbered it.
            (None, Some(j)) if moved_from.contains(&j) => continue,
            (None, Some(j)) => ((None, Some(j + 1)), Some(("added", format!("{to} R{}", j + 1)))),
            (None, None) => continue,
        };
        if let Some((status, place)) = change {
            for (side, r) in [pair.0, pair.1].into_iter().enumerate() {
                if let Some(r) = r {
                    m.sides[side].rows.insert(r, (changes.len(), status));
                }
            }
            let text = texts.get(&pair).copied().unwrap_or_default();
            changes.push(Change::new(status, "행", text.to_owned(), place, sec));
        }
        for &k in pair.0.and_then(|r| cells.get(&r)).into_iter().flatten() {
            let (base_at, other_at) = al.changed[k];
            let [b, o] = mark_cell(&item.cells[k], [&tb, &to], sec, changes);
            m.sides[0].cells.insert(base_at, b);
            m.sides[1].cells.insert(other_at, o);
        }
    }
}

/// Numbers an item's changes in the order a reader meets them.
fn mark_item(item: &Item, sec: usize, changes: &mut Vec<Change>) -> ItemMarks {
    let mut m = ItemMarks::default();
    let (tb, to) = (loc(item.base.as_ref()), loc(item.other.as_ref()));
    let kind = if item.kind == "table" { "표" } else { "문단" };
    let whole = match item.status {
        Status::OnlyBase => Some(("removed", tb.clone())),
        Status::OnlyOther => Some(("added", to.clone())),
        _ if item.moved => Some(("moved", places(&tb, &to))),
        _ => None,
    };
    if let Some((status, place)) = whole {
        let label = item.base.as_ref().or(item.other.as_ref()).map(|l| l.label.clone()).unwrap_or_default();
        m.block = Some(changes.len());
        changes.push(Change::new(status, kind, label, place, sec));
    }
    if let Some(t) = &item.text {
        let parts = weave(&t.base, &t.other);
        m.text = [true, false].map(|base_side| Some(render_parts(&parts, base_side)));
        m.block = Some(changes.len());
        let mut change = Change::new("changed", kind, String::new(), places(&tb, &to), sec);
        change.set_texts(&t.base, &t.other, &parts);
        changes.push(change);
    }
    if let Some(al) = &item.alignment {
        mark_table(item, al, sec, changes, &mut m);
    }
    m
}

// ---------------------------------------------------------------------------
// panes

/// A table at DART's pixel sizes: declared column widths and row heights. Each row
/// carries its aligned position, and a row only the other side has leaves a gap; a
/// cell that spans across a gap spans the gap too.
fn render_table(doc: &Doc, table: &Table, marks: &ItemMarks, side: usize) -> String {
    let own = &marks.sides[side];
    let mut out = String::new();
    let border = doc.attr(table.node, "BORDER").is_none_or(|b| b.trim() != "0");
    // Without COLGROUP widths the browser sizes the columns.
    let sized = !table.cols.is_empty() && table.cols.iter().all(|&w| (1..=10_000).contains(&w));
    let _ = write!(out, "<table class=\"dsd{}\"", if border { "" } else { " nb" });
    if sized {
        let _ = write!(out, " style=\"width:{}px\"><colgroup>", table.cols.iter().sum::<i64>());
        for &w in &table.cols {
            let _ = write!(out, "<col style=\"width:{w}px\">");
        }
        out.push_str("</colgroup>");
    } else {
        out.push('>');
    }
    let count = table.rows.len();
    let mut by_row: Vec<Vec<&Cell>> = vec![Vec::new(); count + 1];
    for cell in &table.cells {
        if let Some(row) = by_row.get_mut(cell.row) {
            row.push(cell);
        }
    }
    // This side's 1-based rows in display order, `None` for a gap.
    let shown: Vec<Option<usize>> = if marks.rows.is_empty() {
        (1..=count).map(Some).collect()
    } else {
        marks.rows.iter().map(|p| if side == 0 { p.0 } else { p.1 }.map(|r| r + 1)).collect()
    };
    // `gaps[r]` gaps follow row `r`; 0 is before the first row.
    let mut gaps = vec![0usize; count + 1];
    let mut above = 0;
    for r in &shown {
        match r {
            Some(r) => above = *r,
            None => gaps[above] += 1,
        }
    }
    // The last row a cell covers, whatever its ROWSPAN claims.
    let last = |c: &Cell| (c.row + c.rowspan.max(1) - 1).min(count).max(c.row);
    // A one-sided column has no cell of its own when every cell over it also
    // covers a paired column, or when only rows that are changes themselves have
    // a cell there. The cells over it in unchanged rows then carry its number
    // too, without its colour, so a step still reaches it; failing those, the
    // cells over it in changed rows do.
    let unmarked: Vec<&Cell> = shown
        .iter()
        .flatten()
        .filter(|r| !own.rows.contains_key(r))
        .flat_map(|&r| by_row.get(r).into_iter().flatten().copied())
        .collect();
    let carried: HashSet<usize> = unmarked
        .iter()
        .filter(|c| !own.cells.contains_key(&(c.row, c.col)) && span_cols(c).all(|k| own.cols.contains_key(&k)))
        .flat_map(|c| span_cols(c))
        .collect();
    let covered: HashSet<usize> = unmarked.iter().flat_map(|c| span_cols(c)).collect();
    let orphans: BTreeMap<usize, Orphan> = own
        .cols
        .iter()
        .filter(|(c, _)| !carried.contains(c))
        .map(|(&c, &(d, _))| (c, Orphan { d, in_marked_rows: !covered.contains(&c) }))
        .collect();
    // Cells that reach below the row last drawn.
    let mut open: Vec<&Cell> = Vec::new();
    for (k, r) in shown.iter().enumerate() {
        if let Some(r) = *r {
            let cells = by_row.get(r).map_or(&[][..], Vec::as_slice);
            open.retain(|c| last(c) > r);
            open.extend(cells.iter().filter(|c| last(c) > r));
            let span = |c: &Cell| last(c) - c.row + 1 + gaps[c.row..last(c)].iter().sum::<usize>();
            render_row(doc, table, own, &orphans, r, k, cells, &span, &mut out);
            continue;
        }
        // Columns that a cell from above covers here take no filler.
        let mut free = vec![true; table.ncols().max(1)];
        for c in &open {
            free.iter_mut().skip(c.col - 1).take(c.colspan.max(1)).for_each(|f| *f = false);
        }
        let _ = write!(out, "<tr class=\"gap\" data-r=\"{k}\">");
        for run in free.chunk_by(|a, b| a == b).filter(|run| run[0]) {
            let _ = write!(out, "<td colspan=\"{}\"></td>", run.len());
        }
        out.push_str("</tr>");
    }
    out.push_str("</table>");
    out
}

/// A one-sided column no cell stands for alone, and where its number goes.
struct Orphan {
    d: usize,
    /// No unchanged row has a cell over it, so changed rows' cells carry it.
    in_marked_rows: bool,
}

/// The 1-based columns a cell covers.
fn span_cols(c: &Cell) -> std::ops::Range<usize> {
    c.col..c.col + c.colspan.max(1)
}

/// Row `r` (1-based) at aligned position `k`. `span` gives a cell's drawn row span;
/// `orphans` are one-sided columns, by number, that no cell stands for alone.
#[allow(clippy::too_many_arguments)] // one caller; a struct would only rename its locals
fn render_row(
    doc: &Doc,
    table: &Table,
    own: &SideMarks,
    orphans: &BTreeMap<usize, Orphan>,
    r: usize,
    k: usize,
    cells: &[&Cell],
    span: &dyn Fn(&Cell) -> usize,
    out: &mut String,
) {
    let row = own.rows.get(&r);
    let _ = write!(out, "<tr data-r=\"{k}\"");
    if let Some((d, status)) = row {
        let _ = write!(out, " class=\"d {status}\" data-d=\"{d}\"");
    }
    if let Some(h) = table.rows.get(r - 1).and_then(|&n| px(doc, n, "HEIGHT")) {
        let _ = write!(out, " style=\"height:{h}px\"");
    }
    out.push('>');
    for &cell in cells {
        let tag = if doc.tree.tag(cell.node) == "TH" { "th" } else { "td" };
        let mut attrs = String::new();
        if cell.colspan > 1 {
            let _ = write!(attrs, " colspan=\"{}\"", cell.colspan);
        }
        let rowspan = span(cell);
        if rowspan > 1 {
            let _ = write!(attrs, " rowspan=\"{rowspan}\"");
        }
        let mark = own.cells.get(&(cell.row, cell.col));
        let mut ds: Vec<usize> = Vec::new();
        if let Some(m) = mark {
            let _ = write!(attrs, " class=\"{}\"", m.class);
            ds.push(m.d);
        } else if row.is_none() && !own.cols.is_empty() {
            // A merged cell belongs to one-sided columns only when it covers no other.
            let cols = span_cols(cell).map(|c| own.cols.get(&c));
            if let Some(cols) = cols.collect::<Option<Vec<_>>>() {
                let _ = write!(attrs, " class=\"d {}\"", cols[0].1);
                ds.extend(cols.iter().map(|(d, _)| d));
            }
        }
        ds.extend(orphans.range(span_cols(cell)).filter(|(_, o)| row.is_none() != o.in_marked_rows).map(|(_, o)| o.d));
        if !ds.is_empty() {
            let ds: Vec<String> = ds.iter().map(usize::to_string).collect();
            let _ = write!(attrs, " data-d=\"{}\"", ds.join(" "));
        }
        let mut style = node_css(doc, cell.node);
        let text = own_text(&doc.tree, cell.node);
        if parse_number(&text).is_some() {
            style.push_str("white-space:nowrap;");
        }
        if !style.is_empty() {
            let _ = write!(attrs, " style=\"{style}\"");
        }
        let body = mark.and_then(|m| m.body.clone()).unwrap_or_else(|| esc_lines(&text));
        let _ = write!(out, "<{tag}{attrs}>{body}</{tag}>");
    }
    out.push_str("</tr>");
}

fn status_class(item: &Item) -> &'static str {
    match item.status {
        Status::Same => "same",
        Status::Changed if item.moved => "moved",
        Status::Changed => "changed",
        Status::OnlyBase => "removed",
        Status::OnlyOther => "added",
    }
}

fn render_side(doc: &Doc, node: Option<NodeId>, item: &Item, marks: &ItemMarks, side: usize) -> String {
    let Some(node) = node else {
        return format!("<p class=\"none\">{} 문서에 없음</p>", SIDES[side]);
    };
    let attrs = |class: &str| match marks.block {
        None => format!("class=\"{class}\""),
        Some(d) => format!("class=\"{class} d {}\" data-d=\"{d}\"", status_class(item)),
    };
    if let Some(t) = doc.table_for_node(node) {
        let table = render_table(doc, t, marks, side);
        return if item.moved {
            let moved = places(&loc(item.base.as_ref()), &loc(item.other.as_ref()));
            format!("<div {}>표 이동 {moved}</div>{table}", attrs("loc"))
        } else if marks.block.is_some() {
            format!("<div class=\"loc\">T{}</div><div {}>{table}</div>", t.index, attrs("one"))
        } else {
            format!("<div class=\"loc\">T{}</div>{table}", t.index)
        };
    }
    let class = match doc.tree.tag(node) {
        "TITLE" => "p ttl",
        "COVER-TITLE" => "p cttl",
        "WARNING" => "p warn",
        _ => "p",
    };
    let body = marks.text[side].clone().unwrap_or_else(|| esc_lines(&own_text(&doc.tree, node)));
    format!("<div {} style=\"{}\">{body}</div>", attrs(class), node_css(doc, node))
}

// ---------------------------------------------------------------------------
// page

const SIDES: [&str; 2] = ["이전", "이후"];

/// Consecutive items under one heading.
struct Section<'a> {
    name: &'a str,
    changes: usize,
    /// Its first item repeats its heading, as a note's opening line does.
    repeated: bool,
    /// The one status all its changes have, else `changed`; `same` without any.
    status: &'static str,
}

impl Section<'_> {
    /// "12. 종속기업투자" as its number and title.
    fn split(&self) -> (&str, &str) {
        if self.name.is_empty() {
            return ("", "문서 앞부분");
        }
        match self.name.split_once(". ") {
            Some((n, t)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => (n, t),
            _ => ("", self.name),
        }
    }
}

/// The section list: a row per section, and a run of two or more unchanged
/// sections as one line that opens into them, so the list leads with what
/// changed. `report.js` writes each row's count.
fn nav(out: &mut String, sections: &[Section]) {
    out.push_str(r#"<nav aria-label="목차">"#);
    let mut k = 0;
    for run in sections.chunk_by(|a, b| a.changes == 0 && b.changes == 0) {
        let fold = run.len() > 1;
        if fold {
            let ((a, first), (b, last)) = (run[0].split(), run[run.len() - 1].split());
            let range = if a.is_empty() || b.is_empty() { String::new() } else { format!("{a} ~ {b}") };
            let _ = write!(
                out,
                r#"<div class="run"><button type="button" class="fold" aria-expanded="false" title="{} ~ {}"><span class="no">{range}</span><span class="t">같은 항목 {}개</span></button>"#,
                esc(first),
                esc(last),
                run.len()
            );
        }
        for s in run {
            let (no, title) = s.split();
            let _ = write!(
                out,
                r##"<a href="#" data-s="{k}" class="{}" title="{title}"><span class="no">{no}</span><span class="t">{title}</span><span class="n"></span></a>"##,
                s.status,
                title = esc(title),
            );
            k += 1;
        }
        if fold {
            out.push_str("</div>");
        }
    }
    out.push_str("</nav>");
}

/// What the report shows, over the section list. Each switch names its key,
/// which `report.js` answers to.
fn toggles(out: &mut String) {
    out.push_str(r#"<div class="toggles" role="group" aria-label="보기">"#);
    for (id, checked, label, title, key) in [
        ("only", "", "변경된 부분만", "변경된 부분만 보기 (O)", 'O'),
        ("fmt", " checked", "표기 차이 표시", "표기만 다른 변경 표시 (F)", 'F'),
    ] {
        let _ = write!(
            out,
            r#"<label title="{title}"><input type="checkbox" role="switch" id="{id}"{checked} aria-keyshortcuts="{key}"> {label}<kbd aria-hidden="true">{key}</kbd></label>"#
        );
    }
    out.push_str("</div>");
}

/// The keys `report.js` answers to, under the section list. The switches
/// show theirs beside them.
fn key_list(out: &mut String) {
    out.push_str(r#"<div class="keys" role="group" aria-label="단축키"><dl>"#);
    for (keys, action) in [
        (&["J"][..], "다음 변경"),
        (&["K"], "이전 변경"),
        (&["Shift", "J"], "다음 변경 항목"),
        (&["Shift", "K"], "이전 변경 항목"),
        (&["/"], "검색"),
        (&["Enter"], "다음 검색 결과"),
        (&["Alt", "C"], "변경 내역만 검색"),
        (&["B"], "왼쪽 패널 숨기기"),
        (&["Esc"], "설명, 검색 닫기"),
    ] {
        // Keys pressed together join with +.
        let caps: Vec<String> = keys.iter().map(|key| format!("<kbd>{key}</kbd>")).collect();
        let _ = write!(out, "<dt>{}</dt><dd>{action}</dd>", caps.join(" + "));
    }
    out.push_str("</dl></div>");
}

const PANEL_ICON: &str = r#"<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" aria-hidden="true"><rect x="1.5" y="2.5" width="13" height="11" rx="1.5"/><path d="M6 2.5v11"/></svg>"#;
const ARROW_ICON: &str = r#"<svg viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.5" role="img" aria-label="에서"><path d="M1 7h11M8 3l4 4-4 4"/></svg>"#;
const FIND_ICON: &str = r#"<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><circle cx="7" cy="7" r="4.5"/><path d="m10.5 10.5 3.5 3.5"/></svg>"#;

/// What is compared, how much changed by tone, the search, and the stepper.
fn header(out: &mut String, c: &Comparison, changes: &[Change]) {
    let _ = write!(
        out,
        r#"<header><button type="button" id="panel" aria-expanded="true" aria-controls="side" aria-label="왼쪽 패널" title="왼쪽 패널 숨기기 또는 보이기 (B)">{PANEL_ICON}</button><div class="files"><span class="file" title="{0}">{0}</span>{ARROW_ICON}<span class="file" title="{1}">{1}</span></div><div class="counts">"#,
        esc(&c.base.file),
        esc(&c.other.file)
    );
    if changes.is_empty() {
        out.push_str("<span>두 문서의 내용이 같습니다.</span>");
    }
    for (tone, label) in
        [("changed", "변경"), ("fmt", "표기"), ("added", "추가"), ("removed", "삭제"), ("moved", "이동")]
    {
        let n = changes.iter().filter(|c| c.tone() == tone).count();
        if n > 0 {
            let _ = write!(out, r#"<span class="count tone {tone}" data-count="{tone}">{label} <b>{n}</b></span>"#);
        }
    }
    let _ = write!(
        out,
        r#"</div><div class="find" role="search">{FIND_ICON}<input type="search" id="find" placeholder="검색 (/)" aria-label="문서 내용 검색" autocomplete="off" spellcheck="false"><output id="found" aria-live="polite"></output><span class="go" title="다음 결과 (Enter), 이전 결과 (Shift+Enter)"><kbd>Enter</kbd> 다음</span><label title="변경된 내용에서만 검색 (Alt+C)"><input type="checkbox" role="switch" id="findin" aria-keyshortcuts="Alt+C"> 변경 내역만<kbd aria-hidden="true">Alt+C</kbd></label></div><div class="ride"><button type="button" id="prev" title="이전 변경 (K), Shift+K는 이전 변경 항목">이전</button><span id="pos">{}</span><button type="button" id="next" title="다음 변경 (J), Shift+J는 다음 변경 항목">다음</button></div></header>"#,
        if changes.is_empty() { "변경 없음".to_owned() } else { format!("- / {}", changes.len()) }
    );
}

/// A self-contained side-by-side report of a comparison and its two documents:
/// each in its own pane at DART's sizes, every change marked in place, numbered,
/// stepped through by key, and described on a card with both values.
/// No external resources are loaded.
pub fn render_html(c: &Comparison, base: &Doc, other: &Doc) -> String {
    let mut changes: Vec<Change> = Vec::new();
    let mut sections: Vec<Section> = Vec::new();
    let mut items: Vec<(usize, &Item, ItemMarks)> = Vec::new();
    for item in &c.items {
        if sections.last().is_none_or(|s| s.name != item.section) {
            let label = item.base.as_ref().or(item.other.as_ref()).map(|l| compact(&l.label)).unwrap_or_default();
            let repeated = !item.section.is_empty() && label.starts_with(&compact(&item.section));
            sections.push(Section { name: &item.section, changes: 0, repeated, status: "same" });
        }
        let sec = sections.len() - 1;
        let first = changes.len();
        items.push((sec, item, mark_item(item, sec, &mut changes)));
        let section = &mut sections[sec];
        for change in &changes[first..] {
            section.status = if section.changes == 0 || section.status == change.s { change.s } else { "changed" };
            section.changes += 1;
        }
    }
    let mut out = String::new();
    let _ = write!(
        out,
        "<!doctype html><html lang=\"ko\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>DSD 비교: {} → {}</title><style>{STYLE}</style></head><body>",
        esc(&c.base.file),
        esc(&c.other.file)
    );
    header(&mut out, c, &changes);
    out.push_str(r#"<main><div class="side" id="side">"#);
    toggles(&mut out);
    nav(&mut out, &sections);
    key_list(&mut out);
    out.push_str(r#"</div><div class="panes">"#);
    for (side, id, info, doc) in [(0, "pb", &c.base, base), (1, "po", &c.other, other)] {
        let _ = write!(
            out,
            r#"<div class="col"><div class="pane-label"><b>{label}</b><span class="file" title="{file}">{file}</span><span class="no">{}</span></div><div class="pane" id="{id}" tabindex="0" role="region" aria-label="{label} 문서">"#,
            esc(info.document.as_deref().unwrap_or("")),
            label = SIDES[side],
            file = esc(&info.file),
        );
        let mut current = None;
        for (sec, item, marks) in &items {
            if current != Some(*sec) {
                let s = &sections[*sec];
                let (no, title) = s.split();
                let no = if no.is_empty() { String::new() } else { format!("<span class=\"no\">{no}</span>") };
                let _ = write!(
                    out,
                    "<h2 class=\"blk sec {}{}\" data-s=\"{sec}\">{no}{}</h2>",
                    s.status,
                    if s.repeated { " rep" } else { "" },
                    esc(title)
                );
                current = Some(*sec);
            }
            let node = if side == 0 { item.base_node } else { item.other_node };
            let _ = write!(
                out,
                "<div class=\"blk {}{}\"><div class=\"in\">{}</div></div>",
                status_class(item),
                if node.is_none() { " void" } else { "" },
                render_side(doc, node, item, marks, side)
            );
        }
        out.push_str("</div></div>");
    }
    // `<` never appears raw, so no text can end the script element.
    let data = serde_json::to_string(&changes).expect("changes serialize").replace('<', "\\u003c");
    let _ = write!(
        out,
        "</div><div id=\"map\" title=\"변경 위치\"></div></main><div id=\"tip\" hidden></div><div id=\"desc\" role=\"status\"></div><script type=\"application/json\" id=\"data\">{data}</script><script>{SCRIPT}</script></body></html>"
    );
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usermarks_become_validated_css() {
        assert_eq!(
            usermark_css("F-BT12  0X1A2B3C BC0XFFFFFF B A-R"),
            format!(
                "font-family:{BATANG};font-size:12pt;color:#1A2B3C;background-color:#FFFFFF;font-weight:700;text-align:right;"
            )
        );
        assert_eq!(usermark_css("F-10 !B"), "font-size:10pt;font-weight:400;");
        // Malformed values never reach the style attribute.
        assert_eq!(usermark_css("0X12;}x BC0XGGGGGG F-999 F-1 Q"), "");
    }

    #[test]
    fn marks_narrow_to_changed_characters() {
        let base = |a: &str, b: &str| render_parts(&weave(a, b), true);
        let other = |a: &str, b: &str| render_parts(&weave(a, b), false);
        // An appended note reference or a swapped syllable marks only those characters.
        assert_eq!(other("가나재고", "가나재고(주9)"), "가나재고<ins>(주9)</ins>");
        assert_eq!(base("갑동의 방침", "을동의 방침"), "<del>갑</del>동의 방침");
        assert_eq!(other("제 4 기", "제 4 기(재작성)"), "제 4 기<ins>(재작성)</ins>");
        // A figure inside a text changes as a whole, without the sentence's punctuation.
        assert_eq!(other("자본금은 1,500백만원,", "자본금은 1,650백만원,"), "자본금은 <ins>1,650</ins>백만원,");
        assert_eq!(base("매출채권은 60.00%이다.", "매출채권은 58.50%이다."), "매출채권은 <del>60.00</del>%이다.");
        // A sign goes with its figure, so a figure that only changes sign is marked whole.
        assert_eq!(base("잔액은 −100백만원입니다.", "잔액은 100백만원입니다."), "잔액은 <del>−100</del>백만원입니다.");
        assert_eq!(other("잔액은 −100백만원입니다.", "잔액은 100백만원입니다."), "잔액은 <ins>100</ins>백만원입니다.");
        assert_eq!(tokens("2024-2025, -3."), ["2024", "-", "2025", ",", " ", "-3", "."]);
        // A rewrite marks whole words; inserted words are marked whole.
        assert_eq!(base("가나다", "라마바"), "<del>가나다</del>");
        assert_eq!(other("가 다", "가 나 다"), "가 <ins>나</ins> 다");
        assert_eq!(other("a<c", "a<b"), "a&lt;<ins>b</ins>");
        // A run too long to align within the budget keeps whole-word marks.
        let long = "가".repeat(8000);
        assert_eq!(other(&long, &format!("{long}나")), format!("<ins>{long}나</ins>"));
    }

    #[test]
    fn woven_texts_give_both_sides_back() {
        for (a, b) in [("가 나\n다", "가  나 라"), ("", "가 나"), ("가 나 다 라", "나 가 라 다"), (" 앞", "앞 ")]
        {
            let parts = weave(a, b);
            assert_eq!(parts.iter().map(|p| p.base.as_str()).collect::<String>(), a);
            assert_eq!(parts.iter().map(|p| p.other.as_str()).collect::<String>(), b);
        }
    }

    #[test]
    fn long_unchanged_stretches_fold_toward_their_changes() {
        let long = "가".repeat(100);
        let parts = folded(&weave(&format!("{long} 끝"), &format!("{long} 마지막")));
        assert_eq!(parts[0], (Mark::Same, format!(" … {} ", "가".repeat(FOLD_CONTEXT - 1))));
        assert_eq!(parts[1..], [(Mark::Old, "끝".into()), (Mark::New, "마지막".into())]);
    }

    #[test]
    fn moved_rows_stand_against_a_gap_on_both_sides() {
        let al = TableAlignment {
            rows: vec![(Some(0), Some(0)), (Some(1), Some(2)), (Some(2), Some(1)), (None, Some(3))],
            moved: HashSet::from([(1, 2)]),
            ..TableAlignment::default()
        };
        assert_eq!(
            display_rows(&al),
            [(Some(0), Some(0)), (Some(1), None), (Some(2), Some(1)), (None, Some(2)), (None, Some(3))]
        );
    }
}
