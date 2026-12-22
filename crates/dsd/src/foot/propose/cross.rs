//! Proposers across tables: statement lines against their notes, and each
//! period's opening balance against the prior period's closing balance.
//!
//! A statement line names its notes (`5,6,32` in a 주석 column, or `(주4)`
//! in its label). When those notes hold the line's amounts for both periods,
//! the match is recorded as a check. Any other amount is a candidate for the
//! agent: with the note cell that holds it, or with the one that by its name
//! and period should and does not. An amount with no such cell is uncovered.
//! Every note a line names is listed with what it shows of the line, and so
//! is a note that shows an unreferenced line. Nothing here is reported as an
//! error unless the relation is an identity: an opening balance always
//! repeats the prior period's closing balance.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

use super::{Grid, Proposals, V, balance_word, equal, key};
use crate::check::Issue;
use crate::compare::note_heading;
use crate::doc::{BLOCK_TEXT_TAGS, Doc, is_scaffold};
use crate::foot::{
    CellPos, Check, Kind, NoteAmount, NoteRef, NoteRefStatus, Rule, Term, col_label, row_label, scale, table_units,
    unit_in_text,
};
use crate::sheets::{SheetKind, Workbook, workbook};
use crate::text::{compact, node_text, node_text_outside_tables};
use crate::xml::NodeId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Period {
    Current,
    Prior,
}

const PRIOR_WORDS: [&str; 5] = ["전기", "(전)", "전분기", "전반기", "전년"];
const CURRENT_WORDS: [&str; 5] = ["당기", "(당)", "당분기", "당반기", "당년"];
/// Longest first, so 당분기 goes before 당기.
const PERIOD_WORDS: [&str; 10] =
    ["전분기", "전반기", "당분기", "당반기", "전기", "전년", "당기", "당년", "(전)", "(당)"];

/// The period a heading names: 당기 (당분기, 당반기, `(당)`) or 전기; None
/// when it names neither or both.
fn period(text: &str) -> Option<Period> {
    let w = compact(text);
    let prior = PRIOR_WORDS.iter().any(|p| w.contains(p));
    let current = CURRENT_WORDS.iter().any(|p| w.contains(p));
    match (current, prior) {
        (true, false) => Some(Period::Current),
        (false, true) => Some(Period::Prior),
        _ => None,
    }
}

fn named(text: &str) -> Option<(Period, bool)> {
    period(text).map(|p| (p, interim(text)))
}

/// An interim period (분기, 반기): its closing balance is not the next
/// period's opening balance, which follows the prior year end.
fn interim(text: &str) -> bool {
    text.contains("분기") || text.contains("반기")
}

impl Grid<'_> {
    /// The current and prior period groups, named by their headings; with
    /// `positional`, also the first and second of exactly two unnamed groups
    /// (a statement lists the current period first, but two unnamed columns
    /// of a note are usually two items, not two periods).
    fn periods(&self, positional: bool) -> Option<(usize, usize)> {
        let named: Vec<Option<Period>> =
            self.groups.iter().map(|g| col_label(self.doc, self.table, g[0]).as_deref().and_then(period)).collect();
        let find = |p: Period| {
            let mut it = named.iter().enumerate().filter(|(_, n)| **n == Some(p)).map(|(i, _)| i);
            let first = it.next();
            first.filter(|_| it.next().is_none())
        };
        match (find(Period::Current), find(Period::Prior)) {
            (Some(c), Some(p)) => Some((c, p)),
            _ if positional && self.groups.len() == 2 && named.iter().all(Option::is_none) => Some((0, 1)),
            _ => None,
        }
    }

    /// target = one cell, of this table or another.
    fn cell_check(&self, rule: Rule, kind: Kind, target: (usize, usize), term: (usize, usize, usize)) -> Check {
        let term = Term { sign: 1, table: term.0, rows: (term.1, term.1), cols: (term.2, term.2) };
        self.check(rule, kind, "x", target, vec![term])
    }
}

/// Note numbers a statement line refers to: a 주석 column's `5,6,32`, or
/// `(주4,24,33)` / `(주석 5)` in the label.
fn note_refs(grid: &Grid, r: usize) -> Vec<u32> {
    let numbers = |s: &str| -> Vec<u32> {
        let mut seen = Vec::new();
        for d in s.split(|c: char| !c.is_ascii_digit()).filter(|d| (1..=2).contains(&d.len())) {
            if let Ok(n) = d.parse()
                && !seen.contains(&n)
            {
                seen.push(n);
            }
        }
        seen
    };
    for c in 1..=grid.table.ncols() {
        if col_label(grid.doc, grid.table, c).is_some_and(|l| compact(&l).contains("주석"))
            && let Some(cell) = grid.table.cell_at_grid(r - 1, c - 1)
            && cell.row == r
        {
            let refs = numbers(&node_text_outside_tables(&grid.doc.tree, cell.node));
            if !refs.is_empty() {
                return refs;
            }
        }
    }
    let label = grid.label[r - 1].as_deref().map(compact).unwrap_or_default();
    label
        .match_indices("(주")
        .filter_map(|(i, _)| label[i..].split_once(')').map(|(inner, _)| numbers(inner)))
        .flatten()
        .collect()
}

/// A note cell holding a statement amount, ranked by how surely it is the
/// line's figure: the same label, then a total row.
#[derive(Debug, Clone, Copy)]
struct Hit {
    at: CellPos,
    score: u8,
    /// The two tables' units are known to compare.
    converted: bool,
}

/// A figure in a note table, with what a statement line is compared to.
struct NoteCell {
    note: u32,
    at: CellPos,
    /// The row's label, as `key`.
    label: String,
    /// The row is a total.
    total: bool,
    /// The period the column's header names.
    column: Option<Period>,
    /// The period the column's header names, else the table's caption.
    period: Option<Period>,
    /// In the table's own unit.
    value: f64,
}

/// A numbered note the document holds.
#[derive(Default)]
struct Note {
    title: String,
    /// The title without its number, as `key`.
    name: String,
    tables: usize,
}

/// The document's notes by number, and every non-zero figure in their tables.
fn read_notes(doc: &Doc, wb: &Workbook) -> (HashMap<u32, Note>, Vec<NoteCell>) {
    let mut notes: HashMap<u32, Note> = HashMap::new();
    let mut number_of: HashMap<usize, u32> = HashMap::new();
    for (i, sheet) in wb.sheets.iter().enumerate() {
        if sheet.kind == SheetKind::Note
            && let Some((n, name)) = note_heading(&sheet.title)
        {
            number_of.insert(i, n);
            notes.entry(n).or_insert_with(|| Note { title: sheet.title.clone(), name: key(&name), tables: 0 });
        }
    }
    let captions = table_periods(doc).0;
    let mut cells = Vec::new();
    for p in &wb.placements {
        let Some(&n) = number_of.get(&p.sheet) else { continue };
        notes.entry(n).or_default().tables += 1;
        let g = Grid::new(doc, &doc.tables[p.table - 1]);
        let caption = captions[p.table - 1].map(|(period, _)| period);
        let columns: Vec<(usize, Option<Period>)> =
            g.figure_cols.iter().map(|&c| (c, col_label(doc, g.table, c).as_deref().and_then(period))).collect();
        for row in g.data_rows() {
            let label = g.label[row - 1].as_deref().map(key).unwrap_or_default();
            let total = g.rank(row).is_some();
            for &(col, column) in &columns {
                let V::Num(value) = g.at(row, col) else { continue };
                if value != 0.0 {
                    let at = CellPos { table: p.table, row, col };
                    let period = column.or(caption);
                    cells.push(NoteCell { note: n, at, label: label.clone(), total, column, period, value });
                }
            }
        }
    }
    (notes, cells)
}

/// A statement line's amount in one period.
#[derive(Clone, Copy)]
struct Amount {
    period: Period,
    col: usize,
    value: f64,
}

/// Whether a heading names a fiscal term, such as `제 5 기`.
fn fiscal_term(label: &str) -> bool {
    label.split(" / ").map(compact).any(|part| {
        part.strip_prefix('제').is_some_and(|rest| {
            let after = rest.trim_start_matches(|c: char| c.is_ascii_digit());
            after.len() < rest.len() && after.starts_with('기')
        })
    })
}

/// The columns of a statement whose periods are known: the current and the
/// prior one, or the only one it shows (the current one when its heading
/// names a term but not which). None for any other layout (an equity
/// statement's components, a quarter beside its cumulative figures).
fn statement_periods(grid: &Grid) -> Option<Vec<(Period, usize)>> {
    if let Some((cur, prior)) = grid.periods(true) {
        return Some(vec![(Period::Current, cur), (Period::Prior, prior)]);
    }
    let [only] = &grid.groups[..] else { return None };
    let label = col_label(grid.doc, grid.table, only[0])?;
    let named = period(&label).or_else(|| fiscal_term(&label).then_some(Period::Current))?;
    Some(vec![(named, 0)])
}

/// Statement lines against the notes they name. Every amount of a line that
/// names a note with tables ends up as a check, a candidate, or uncovered;
/// every note a line names is accounted for in `note_refs`.
pub(super) fn statement_notes(doc: &Doc, out: &mut Proposals) {
    let wb = match workbook(doc) {
        Ok(wb) => wb,
        Err(e) => {
            out.warnings.push(Issue::warning(
                "statement-notes-skipped",
                format!("statement lines were not matched with their notes: {}", e.message),
            ));
            return;
        }
    };
    let units = table_units(doc);
    let (notes, cells) = read_notes(doc, &wb);
    for p in wb.placements.iter().filter(|p| wb.sheets[p.sheet].kind == SheetKind::Statement) {
        let grid = Grid::new(doc, &doc.tables[p.table - 1]);
        let statement = Statement {
            periods: statement_periods(&grid),
            // The note figures in this statement's unit; one in an unknown
            // unit compares as is, and its check then needs judgment.
            figures: cells
                .iter()
                .map(|c| {
                    let factor = scale(&units, c.at.table, p.table).ok();
                    Figure { cell: c, value: c.value * factor.unwrap_or(1.0), converted: factor.is_some() }
                })
                .collect(),
            section: &wb.sheets[p.sheet].title,
            notes: &notes,
            grid,
        };
        statement.compare(out);
    }
}

/// A note figure in a statement's unit.
struct Figure<'a> {
    cell: &'a NoteCell,
    value: f64,
    /// Whether the two tables' units are known to compare.
    converted: bool,
}

struct Statement<'a> {
    grid: Grid<'a>,
    periods: Option<Vec<(Period, usize)>>,
    figures: Vec<Figure<'a>>,
    section: &'a str,
    notes: &'a HashMap<u32, Note>,
}

impl Statement<'_> {
    fn compare(&self, out: &mut Proposals) {
        // Lines above the first figure, or in a table without one, name notes too.
        let rows: Vec<(usize, Vec<u32>)> = (1..=self.grid.nrows).map(|r| (r, note_refs(&self.grid, r))).collect();
        // A statement that names no note at all does not use references.
        if rows.iter().all(|(_, refs)| refs.is_empty()) {
            return;
        }
        for (r, refs) in rows {
            let amounts = self.amounts(r);
            let line = self.grid.label[r - 1].as_deref().map(key).unwrap_or_default();
            let entries: Vec<NoteRef> = refs.iter().map(|&n| self.reference(r, &line, n, &amounts)).collect();
            let shown = entries.iter().any(|e| matches!(e.status, NoteRefStatus::Found | NoteRefStatus::Partial));
            out.note_refs.extend(entries);
            if !shown {
                self.uncited(r, &line, &refs, &amounts, out);
            }
            // A note the document does not hold (or holds without tables) is
            // nothing to compare against; its reference says so.
            if refs.iter().any(|n| self.notes.get(n).is_some_and(|note| note.tables > 0)) {
                self.propose(r, &line, &refs, &amounts, out);
            }
        }
    }

    /// The line's non-zero amounts, by period.
    fn amounts(&self, r: usize) -> Vec<Amount> {
        if !self.grid.data_rows().contains(&r) {
            return Vec::new();
        }
        self.periods
            .iter()
            .flatten()
            .filter_map(|&(period, g)| match self.grid.in_group(&self.grid.groups[g], r) {
                Some((col, V::Num(value))) if value != 0.0 => Some(Amount { period, col, value }),
                _ => None,
            })
            .collect()
    }

    /// The cells of the notes `among` that hold an amount. A column headed
    /// with the other period never holds this one's.
    fn hits(&self, line: &str, among: &[u32], amount: Amount) -> Vec<Hit> {
        self.figures
            .iter()
            .filter(|f| among.contains(&f.cell.note))
            .filter(|f| f.cell.column.is_none_or(|p| p == amount.period) && equal(f.value, amount.value))
            .map(|f| {
                let score = if !line.is_empty() && f.cell.label == line { 2 } else { u8::from(f.cell.total) };
                Hit { at: f.cell.at, score, converted: f.converted }
            })
            .collect()
    }

    /// Whether a note's figure is the line's by name: its row has the line's
    /// label, or is a total in the note titled so.
    fn named(&self, line: &str, cell: &NoteCell) -> bool {
        !line.is_empty()
            && (cell.label == line || (cell.total && self.notes.get(&cell.note).is_some_and(|n| n.name == line)))
    }

    /// Where a note the line names shows its amounts: in units that compare,
    /// and each amount in a cell of its own.
    fn reference(&self, r: usize, line: &str, n: u32, amounts: &[Amount]) -> NoteRef {
        let note = self.notes.get(&n);
        let comparable = self.figures.iter().any(|f| f.cell.note == n && f.converted);
        let hits: Vec<Vec<Hit>> =
            amounts.iter().map(|&a| self.hits(line, &[n], a).into_iter().filter(|h| h.converted).collect()).collect();
        let mut found: Vec<Option<CellPos>> = hits.iter().map(|h| best(h).map(|h| h.at)).collect();
        if let [first, second] = &hits[..]
            && !first.is_empty()
            && !second.is_empty()
        {
            // Without two cells, the one cell confirms one amount only.
            found = match pair(first, second) {
                Some((a, b)) => vec![Some(a.at), Some(b.at)],
                None => vec![found[0], None],
            };
        }
        let amounts: Vec<NoteAmount> =
            amounts.iter().zip(found).map(|(a, found)| NoteAmount { col: a.col, found }).collect();
        let found = amounts.iter().filter(|a| a.found.is_some()).count();
        let status = match note {
            None => NoteRefStatus::Missing,
            Some(note) if note.tables == 0 => NoteRefStatus::NoTables,
            Some(_) if amounts.is_empty() || !comparable => NoteRefStatus::NotCompared,
            Some(_) if found == amounts.len() => NoteRefStatus::Found,
            Some(_) if found > 0 => NoteRefStatus::Partial,
            Some(_) => NoteRefStatus::NotFound,
        };
        self.note_ref(r, n, status, amounts)
    }

    fn note_ref(&self, r: usize, n: u32, status: NoteRefStatus, amounts: Vec<NoteAmount>) -> NoteRef {
        NoteRef {
            table: self.grid.table.index,
            row: r,
            row_label: row_label(self.grid.doc, self.grid.table, r),
            section: self.section.to_owned(),
            note: n,
            note_title: self.notes.get(&n).map(|note| note.title.clone()),
            status,
            amounts,
        }
    }

    /// Notes the line does not name that show both its amounts under its
    /// name, in two cells: one amount, or another name, is a coincidence.
    fn uncited(&self, r: usize, line: &str, refs: &[u32], amounts: &[Amount], out: &mut Proposals) {
        let &[a, b] = amounts else { return };
        let of = |amount: Amount| {
            self.figures.iter().filter(move |f| {
                f.converted
                    && f.cell.column.is_none_or(|p| p == amount.period)
                    && equal(f.value, amount.value)
                    && self.named(line, f.cell)
            })
        };
        let mut found: BTreeMap<u32, (CellPos, CellPos)> = BTreeMap::new();
        for x in of(a).filter(|x| !refs.contains(&x.cell.note)) {
            if let Some(y) = of(b).find(|y| y.cell.note == x.cell.note && y.cell.at != x.cell.at) {
                found.entry(x.cell.note).or_insert((x.cell.at, y.cell.at));
            }
        }
        for (n, (x, y)) in found {
            let amounts = vec![NoteAmount { col: a.col, found: Some(x) }, NoteAmount { col: b.col, found: Some(y) }];
            out.uncited.push(self.note_ref(r, n, NoteRefStatus::Found, amounts));
        }
    }

    /// The note figure that should be an amount the notes do not show: beside
    /// the line's other amount in a row of two figures, else the closest one
    /// under the line's name for its period.
    fn nearest(&self, line: &str, refs: &[u32], amount: Amount, other: Option<Hit>) -> Option<CellPos> {
        let cited = || self.figures.iter().filter(|f| f.converted && refs.contains(&f.cell.note));
        if let Some(o) = other.filter(|o| o.score > 0) {
            let row: Vec<&Figure> =
                cited().filter(|f| (f.cell.at.table, f.cell.at.row) == (o.at.table, o.at.row)).collect();
            if let [x, y] = row[..] {
                let beside = if x.cell.at == o.at { y } else { x };
                if beside.cell.column.is_none_or(|p| p == amount.period) {
                    return Some(beside.cell.at);
                }
            }
        }
        cited()
            .filter(|f| f.cell.period == Some(amount.period) && self.named(line, f.cell))
            .min_by(|x, y| (x.value - amount.value).abs().total_cmp(&(y.value - amount.value).abs()))
            .map(|f| f.cell.at)
    }

    fn propose(&self, r: usize, line: &str, refs: &[u32], amounts: &[Amount], out: &mut Proposals) {
        let emit = |at: CellPos, amount: Amount| {
            let mut check =
                self.grid.cell_check(Rule::StatementNote, Kind::Cross, (r, amount.col), (at.table, at.row, at.col));
            check.id = format!("{}/T{}", check.id, at.table);
            check
        };
        let hits: Vec<Vec<Hit>> = amounts.iter().map(|&a| self.hits(line, refs, a)).collect();
        if let ([a, b], [first, second]) = (amounts, &hits[..])
            && let Some((x, y)) = pair(first, second)
        {
            out.checks.push(emit(x.at, *a));
            out.checks.push(emit(y.at, *b));
            return;
        }
        // One amount, one note cell for both, or an amount the notes do not
        // show: for the agent to judge, each amount on its own.
        for (i, &amount) in amounts.iter().enumerate() {
            let other = hits.iter().enumerate().filter(|&(j, _)| j != i).find_map(|(_, h)| best(h));
            if let Some(hit) = best(&hits[i]) {
                out.candidates.push(emit(hit.at, amount));
            } else if let Some(at) = self.nearest(line, refs, amount, other) {
                out.candidates.push(emit(at, amount));
            } else {
                out.uncovered.push((Kind::Cross, self.grid.table.index, r, amount.col));
            }
        }
    }
}

fn best(hits: &[Hit]) -> Option<Hit> {
    hits.iter().copied().max_by_key(|h| (h.score, Reverse(h.at)))
}

/// Two distinct note cells holding a line's two amounts: one note row with
/// both periods side by side, else the best two.
fn pair(first: &[Hit], second: &[Hit]) -> Option<(Hit, Hit)> {
    let pairs = || first.iter().flat_map(|a| second.iter().map(move |b| (*a, *b))).filter(|(a, b)| a.at != b.at);
    pairs()
        .filter(|(a, b)| (a.at.table, a.at.row) == (b.at.table, b.at.row))
        .max_by_key(|(a, b)| (a.score.max(b.score), Reverse((a.at.table, a.at.row))))
        .or_else(|| pairs().max_by_key(|(a, b)| (a.score + b.score, Reverse((a.at, b.at)))))
}

/// Opening balances of the current period against the prior period's
/// closing balances: within one table with a 당기 and a 전기 column, and
/// between a pair of movement tables, one per period.
pub(super) fn prior_closings(doc: &Doc, out: &mut Proposals) {
    let grids: Vec<Option<Grid>> = doc
        .tables
        .iter()
        .map(|t| {
            let g = (!t.oversized && !t.rows.is_empty() && t.ncols() > 0).then(|| Grid::new(doc, t))?;
            (!g.figure_cols.is_empty()).then_some(g)
        })
        .collect();
    for g in grids.iter().flatten() {
        within(g, out);
    }
    let (periods, headings) = table_periods(doc);
    // A pair stays within one section (note or statement), so neighbouring
    // schedules of other notes are never compared.
    let sections = crate::foot::table_sections(doc);
    // Two tables fit when they are in one section, share their schedule's
    // description (so two schedules of one note are never compared), name
    // opposite periods (the prior one a year end), and have the same columns
    // (당기 취득원가 with 전기 취득원가, even when 당기 감가상각누계액 sits
    // between them), within a few tables of each other.
    let fits = |i: usize, j: usize| -> bool {
        let (Some(a), Some(b)) = (&grids[i], &grids[j]) else { return false };
        let (Some((pa, ia)), Some((pb, ib))) = (periods[i], periods[j]) else { return false };
        let year_end = |p: Period, interim: bool| !(p == Period::Prior && interim);
        i.abs_diff(j) < 7
            && sections[i].is_some()
            && sections[j] == sections[i]
            && headings[i].is_some()
            && headings[j] == headings[i]
            && pa != pb
            && year_end(pa, ia)
            && year_end(pb, ib)
            && shape(a) == shape(b)
    };
    let fitting = |i: usize| -> Vec<usize> {
        (i.saturating_sub(6)..grids.len().min(i + 7)).filter(|&j| j != i && fits(i, j)).collect()
    };
    for i in 0..grids.len() {
        // A pair only when each is the other's one fitting table: two
        // candidates on either side leave the schedule ambiguous.
        let [j] = fitting(i)[..] else { continue };
        if j < i || fitting(j) != [i] {
            continue;
        }
        let (Some(a), Some(b)) = (&grids[i], &grids[j]) else { continue };
        let (current, prior) = if periods[i].is_some_and(|(p, _)| p == Period::Current) { (a, b) } else { (b, a) };
        across_columns(current, prior, out);
        across_rows(current, prior, out);
    }
}

/// A table's figure columns by label, to pair one period's table with the
/// other's.
fn shape(g: &Grid) -> Vec<String> {
    g.figure_cols.iter().map(|&c| col_label(g.doc, g.table, c).map(|l| key(&l)).unwrap_or_default()).collect()
}

/// `기초` in the current period's column = `기말` in the prior period's.
fn within(g: &Grid, out: &mut Proposals) {
    let Some((cur, prior)) = g.periods(false) else { return };
    if col_label(g.doc, g.table, g.groups[prior][0]).is_some_and(|l| interim(&l)) {
        return;
    }
    let top = g.top();
    let rows: Vec<usize> = g.data_rows().filter(|&r| g.participates(r) && g.level(r) == top).collect();
    for (i, &o) in rows.iter().enumerate() {
        if !g.is_opening(o) {
            continue;
        }
        let Some(&c) = rows[i + 1..].iter().take_while(|&&r| !g.is_opening(r)).find(|&&r| g.is_closing(r)) else {
            continue;
        };
        let (Some((oc, V::Num(_))), Some((cc, V::Num(_)))) =
            (g.in_group(&g.groups[cur], o), g.in_group(&g.groups[prior], c))
        else {
            continue;
        };
        out.checks.push(g.cell_check(Rule::PriorClosing, Kind::Movement, (o, oc), (g.table.index, c, cc)));
    }
}

/// Movement tables with 기초 and 기말 columns: each row's opening in the
/// current table = the same row's closing in the prior table.
fn across_columns(current: &Grid, prior: &Grid, out: &mut Proposals) {
    let col = |g: &Grid, word: &str| {
        g.figure_cols.iter().copied().find(|&c| col_label(g.doc, g.table, c).is_some_and(|l| balance_word(&l, word)))
    };
    let (Some(open), Some(close)) = (col(current, "기초"), col(prior, "기말")) else { return };
    let labels = |g: &Grid| unique(g.data_rows().filter_map(|r| Some((g.label[r - 1].as_deref().map(key)?, r))));
    let (mine, theirs) = (labels(current), labels(prior));
    let mut rows: Vec<(usize, usize)> = mine.iter().filter_map(|(k, &r)| Some((r, *theirs.get(k)?))).collect();
    rows.sort_unstable();
    for (r, pr) in rows {
        if matches!(current.at(r, open), V::Num(_)) && matches!(prior.at(pr, close), V::Num(_)) {
            out.checks.push(current.cell_check(
                Rule::PriorClosing,
                Kind::Movement,
                (r, open),
                (prior.table.index, pr, close),
            ));
        }
    }
}

/// Movement tables with 기초 and 기말 rows: each column's opening in the
/// current table = the same column's closing in the prior table.
fn across_rows(current: &Grid, prior: &Grid, out: &mut Proposals) {
    let row = |g: &Grid, opening: bool| {
        g.data_rows().find(|&r| g.participates(r) && if opening { g.is_opening(r) } else { g.is_closing(r) })
    };
    let (Some(open), Some(close)) = (row(current, true), row(prior, false)) else { return };
    let labels = |g: &Grid| {
        unique(g.figure_cols.iter().filter_map(|&c| Some((col_label(g.doc, g.table, c).map(|l| key(&l))?, c))))
    };
    let (mine, theirs) = (labels(current), labels(prior));
    let mut cols: Vec<(usize, usize)> = mine.iter().filter_map(|(k, &c)| Some((c, *theirs.get(k)?))).collect();
    cols.sort_unstable();
    for (c, pc) in cols {
        if matches!(current.at(open, c), V::Num(_)) && matches!(prior.at(close, pc), V::Num(_)) {
            out.checks.push(current.cell_check(
                Rule::PriorClosing,
                Kind::Movement,
                (open, c),
                (prior.table.index, close, pc),
            ));
        }
    }
}

/// Labels that occur once, with their row or column; a repeated label (two
/// 소계 rows) cannot say which of its rows pairs with the other table's.
fn unique(labelled: impl Iterator<Item = (String, usize)>) -> std::collections::BTreeMap<String, usize> {
    let mut seen: HashMap<String, Option<usize>> = HashMap::new();
    for (k, i) in labelled.filter(|(k, _)| !k.is_empty()) {
        seen.entry(k).and_modify(|e| *e = None).or_insert(Some(i));
    }
    seen.into_iter().filter_map(|(k, i)| Some((k, i?))).collect()
}

/// Each table's period and whether it is an interim one, from its own header
/// row or the caption just before it (`<당기>`, `(2) 전분기`), None when
/// neither names one; and the description heading its schedule.
/// Per table: its period and whether it is interim, and its schedule's heading.
type TablePeriods = (Vec<Option<(Period, bool)>>, Vec<Option<String>>);

fn table_periods(doc: &Doc) -> TablePeriods {
    struct Walk<'a> {
        doc: &'a Doc,
        periods: Vec<Option<(Period, bool)>>,
        previous: Option<(Period, bool)>,
        /// The last line that is neither a period nor a unit caption: the
        /// schedule's description, shared by its 당기 and 전기 tables.
        heading: Option<String>,
        headings: Vec<Option<String>>,
    }
    impl Walk<'_> {
        fn line(&mut self, line: &str) {
            if line.trim().is_empty() {
                return;
            }
            if let Some(p) = named(line) {
                self.previous = Some(p);
                // A period caption that also names its schedule (당기 취득원가)
                // describes the schedule too.
                let rest = PERIOD_WORDS.iter().fold(line.to_owned(), |l, w| l.replace(w, ""));
                if !key(&rest).is_empty() {
                    self.heading = Some(key(&rest));
                }
            } else if unit_in_text(line).is_none() {
                self.previous = None;
                self.heading = Some(key(line));
            }
        }
    }
    impl Walk<'_> {
        fn walk(&mut self, node: NodeId) {
            let doc = self.doc;
            let tree = &doc.tree;
            for &child in tree.children(node) {
                let tag = tree.tag(child);
                if is_scaffold(tag) || tag == "DOCUMENT-HEADER" {
                    continue;
                }
                if let Some(table) = doc.table_for_node(child) {
                    let first_row: String = table
                        .cells
                        .iter()
                        .filter(|c| c.row == 1)
                        .map(|c| node_text_outside_tables(tree, c.node))
                        .collect::<Vec<_>>()
                        .join(" ");
                    if table.rows.len() == 1 {
                        // A one-row table is a caption for the next table; a
                        // unit caption keeps the period named before it.
                        self.line(&first_row);
                        continue;
                    }
                    self.periods[table.index - 1] = named(&first_row).or(self.previous.take());
                    self.headings[table.index - 1].clone_from(&self.heading);
                } else if BLOCK_TEXT_TAGS.contains(&tag) {
                    let text = node_text(tree, child, false);
                    for line in text.lines() {
                        self.line(line);
                    }
                } else {
                    self.walk(child);
                }
            }
        }
    }
    let n = doc.tables.len();
    let mut w = Walk { doc, periods: vec![None; n], previous: None, heading: None, headings: vec![None; n] };
    w.walk(doc.root());
    (w.periods, w.headings)
}

#[cfg(test)]
mod tests {
    use crate::doc::Doc;
    use crate::foot::NoteRefStatus::{Found, Missing, NoTables, NotCompared, NotFound, Partial};
    use crate::foot::testing::{doc, table};
    use crate::foot::{NoteRef, NoteRefStatus, Report, Status, foot};

    /// A balance sheet naming notes 4 to 7, and those notes.
    fn report() -> Doc {
        let statement = table(
            &["과 목", "주 석", "당 기", "전 기"],
            &[
                &["현금및현금성자산", "4", "1,000", "900"],
                &["매출채권", "5", "500", "400"],
                &["재고자산", "6", "300", "200"],
                &["선급금", "7", "80", "70"],
            ],
        );
        let notes = [
            "<P>4. 현금및현금성자산</P><P>(단위: 원)</P>",
            &table(
                &["구 분", "당기말", "전기말"],
                &[&["보통예금", "600", "500"], &["정기예금", "400", "400"], &["합 계", "1,000", "900"]],
            ),
            "<P>5. 매출채권</P><P>(단위: 원)</P>",
            &table(&["구 분", "당기말", "전기말"], &[&["매출채권", "500", "450"]]),
            "<P>6. 재고자산</P><P>(단위: 원)</P>",
            &table(
                &["구 분", "당 기", "전 기"],
                &[&["기초", "200", "150"], &["  매입", "100", "50"], &["기말", "300", "200"]],
            ),
            "<P>7. 선급금</P><P>(단위: 원)</P>",
            &table(&["구 분", "당기말", "전기말"], &[&["선급금", "8", "7"]]),
        ]
        .concat();
        doc(&format!(
            "<SECTION-1><TITLE>재 무 제 표</TITLE><TABLE><COLGROUP><COL/></COLGROUP><TBODY><TR><TD>재 무 상 태 표</TD></TR></TBODY></TABLE><P>(단위: 원)</P>{statement}</SECTION-1>\
             <SECTION-1><TITLE>주 석</TITLE>{notes}</SECTION-1>"
        ))
    }

    fn ids(results: &[crate::foot::CheckResult]) -> Vec<(String, Status)> {
        results.iter().map(|c| (c.id.clone(), c.status)).collect()
    }

    fn cross(r: &Report) -> Vec<(String, Status)> {
        ids(&r.checks).into_iter().filter(|(id, _)| id.starts_with("x:")).collect()
    }

    #[test]
    fn statement_lines_match_their_notes_for_every_period() {
        let r = foot(&report());
        assert_eq!(
            cross(&r),
            [
                ("x:T2.R2.C3/T3".to_owned(), Status::Pass),
                ("x:T2.R2.C4/T3".to_owned(), Status::Pass),
                ("x:T2.R4.C3/T5".to_owned(), Status::Pass),
                ("x:T2.R4.C4/T5".to_owned(), Status::Pass),
                // 6. 재고자산 also opens the current period with the prior closing.
                ("x:T5.R2.C2".to_owned(), Status::Pass),
            ]
        );
        let cash: Vec<(usize, usize, usize)> = r.checks
            [r.checks.iter().position(|c| c.id == "x:T2.R2.C3/T3").unwrap()..][..2]
            .iter()
            .map(|c| (c.terms[0].table, c.terms[0].rows.0, c.terms[0].cols.0))
            .collect();
        assert_eq!(cash, [(3, 4, 2), (3, 4, 3)], "the note's total row, side by side");
        // 5. 매출채권 shows the current amount only, and 7. 선급금 neither:
        // candidates against the figures under their names, not errors.
        assert_eq!(
            candidates(&r),
            [
                ("x:T2.R3.C3/T4", Status::Pass, Some(0.0)),
                ("x:T2.R3.C4/T4", Status::Fail, Some(-50.0)),
                ("x:T2.R5.C3/T6", Status::Fail, Some(72.0)),
                ("x:T2.R5.C4/T6", Status::Fail, Some(63.0)),
            ]
        );
        assert!(r.uncovered.is_empty());
        assert_eq!(references(&r.note_refs), [(2, 4, Found), (3, 5, Partial), (4, 6, Found), (5, 7, NotFound)]);
    }

    #[test]
    fn a_note_in_another_unit_matches_after_conversion() {
        let d = doc(&format!(
            "<SECTION-1><TITLE>재 무 제 표</TITLE><TABLE><COLGROUP><COL/></COLGROUP><TBODY><TR><TD>재 무 상 태 표</TD></TR></TBODY></TABLE><P>(단위: 원)</P>{}</SECTION-1>\
             <SECTION-1><TITLE>주 석</TITLE><P>4. 현금</P><P>(단위: 천원)</P>{}</SECTION-1>",
            table(&["과 목", "주 석", "당 기", "전 기"], &[&["현금", "4", "1,500,000", "1,200,000"]]),
            table(&["구 분", "당기말", "전기말"], &[&["현금", "1,500", "1,200"]]),
        ));
        assert_eq!(
            cross(&foot(&d)),
            [("x:T2.R2.C3/T3".to_owned(), Status::Pass), ("x:T2.R2.C4/T3".to_owned(), Status::Pass)]
        );
    }

    /// A statement naming note 4, and note 4's table with `header` and one row.
    fn statement_and_note(statement: (&str, &str), header: (&str, &str), note: (&str, &str)) -> Doc {
        doc(&format!(
            "<SECTION-1><TITLE>재 무 제 표</TITLE><TABLE><COLGROUP><COL/></COLGROUP><TBODY><TR><TD>재 무 상 태 표</TD></TR></TBODY></TABLE><P>(단위: 원)</P>{}</SECTION-1>\
             <SECTION-1><TITLE>주 석</TITLE><P>4. 현금</P><P>(단위: 원)</P>{}</SECTION-1>",
            table(&["과 목", "주 석", "당 기", "전 기"], &[&["현금", "4", statement.0, statement.1]]),
            table(&["구 분", header.0, header.1], &[&["현금", note.0, note.1]]),
        ))
    }

    #[test]
    fn a_note_amount_matches_only_its_own_period() {
        // The note swaps the amounts under its period headings.
        let r = foot(&statement_and_note(("100", "80"), ("당기말", "전기말"), ("80", "100")));
        assert!(cross(&r).is_empty());
        assert_eq!(
            candidates(&r),
            [("x:T2.R2.C3/T3", Status::Fail, Some(20.0)), ("x:T2.R2.C4/T3", Status::Fail, Some(-20.0))]
        );
    }

    fn candidates(r: &Report) -> Vec<(&str, Status, Option<f64>)> {
        r.candidates.iter().map(|c| (c.id.as_str(), c.status, c.difference)).collect()
    }

    /// Statement row, note number, and status.
    fn references(refs: &[NoteRef]) -> Vec<(usize, u32, NoteRefStatus)> {
        refs.iter().map(|r| (r.row, r.note, r.status)).collect()
    }

    /// A statement (T2) with `header` and `rows`, and `notes` after it.
    fn with_notes(header: &[&str], rows: &[&[&str]], notes: &str) -> Doc {
        doc(&format!(
            "<SECTION-1><TITLE>재 무 제 표</TITLE><TABLE><COLGROUP><COL/></COLGROUP><TBODY><TR><TD>재 무 상 태 표</TD></TR></TBODY></TABLE><P>(단위: 원)</P>{}</SECTION-1>\
             <SECTION-1><TITLE>주 석</TITLE>{notes}</SECTION-1>",
            table(header, rows)
        ))
    }

    fn note(title: &str, header: &[&str], rows: &[&[&str]]) -> String {
        format!("<P>{title}</P><P>(단위: 원)</P>{}", table(header, rows))
    }

    const PERIODS: [&str; 4] = ["과 목", "주 석", "당 기", "전 기"];
    const ENDS: [&str; 3] = ["구 분", "당기말", "전기말"];

    #[test]
    fn an_amount_one_off_from_its_note_is_a_failing_candidate() {
        let r = foot(&statement_and_note(("1,001", "900"), ("당기말", "전기말"), ("1,000", "900")));
        let expected = [("x:T2.R2.C3/T3", Status::Fail, Some(1.0)), ("x:T2.R2.C4/T3", Status::Pass, Some(0.0))];
        assert_eq!(candidates(&r), expected);
        // Unnamed note columns: the figure beside the matching period's.
        let r = foot(&statement_and_note(("1,001", "900"), ("제 5 기", "제 4 기"), ("1,000", "900")));
        assert_eq!(candidates(&r), expected);
        // The total row of the note titled as the line.
        let r = foot(&with_notes(
            &PERIODS,
            &[&["현금", "4", "1,001", "901"]],
            &note("4. 현금", &ENDS, &[&["예금", "600", "500"], &["수표", "400", "400"], &["합 계", "1,000", "900"]]),
        ));
        assert_eq!(
            candidates(&r),
            [("x:T2.R2.C3/T3", Status::Fail, Some(1.0)), ("x:T2.R2.C4/T3", Status::Fail, Some(1.0))]
        );
        assert_eq!((r.counts.fail, r.uncovered.len()), (0, 0), "to judge, not a finding");
    }

    #[test]
    fn an_amount_without_a_counterpart_stays_uncovered_beside_a_match() {
        let r = foot(&with_notes(
            &PERIODS,
            &[&["현금", "4", "1,000", "900"]],
            &note("4. 금융상품", &ENDS, &[&["예금", "600", "900"], &["수표", "50", "40"]]),
        ));
        assert_eq!(candidates(&r), [("x:T2.R2.C4/T3", Status::Pass, Some(0.0))]);
        let uncovered: Vec<usize> = r.uncovered.iter().map(|u| u.cell.col).collect();
        assert_eq!(uncovered, [3]);
    }

    #[test]
    fn a_statement_of_one_period_yields_candidates() {
        let r = foot(&with_notes(
            &["과 목", "주 석", "당 기"],
            &[&["현금", "4", "1,000"], &["예금", "4", "70"]],
            &note("4. 현금", &ENDS, &[&["현금", "1,000", "900"]]),
        ));
        assert_eq!(candidates(&r), [("x:T2.R2.C3/T3", Status::Pass, Some(0.0))]);
        assert_eq!(r.uncovered.len(), 1);
        assert_eq!(references(&r.note_refs), [(2, 4, Found), (3, 4, NotFound)]);
    }

    #[test]
    fn every_named_note_is_accounted_for() {
        let r = foot(&with_notes(
            &PERIODS,
            &[
                &["현금", "4,5,4", "1,000", "900"],
                &["담보", "6", "-", "-"],
                &["차입금", "7,9", "30", "20"],
                &["기타", "5", "-", "-"],
            ],
            &[
                note("4. 현금", &ENDS, &[&["현금", "1,000", "900"]]),
                note("5. 매출채권", &ENDS, &[&["매출채권", "8", "7"]]),
                "<P>6. 담보제공자산</P><P>해당 없음</P><P>7. 약정사항</P><P>해당 없음</P>".to_owned(),
            ]
            .concat(),
        ));
        assert_eq!(
            references(&r.note_refs),
            [(2, 4, Found), (2, 5, NotFound), (3, 6, NoTables), (4, 7, NoTables), (4, 9, Missing), (5, 5, NotCompared)]
        );
        assert_eq!((r.counts.note_refs, r.counts.missing_notes), (6, 1));
        assert!(r.candidates.is_empty() && r.uncovered.is_empty(), "nothing to compare 차입금 with");
        assert_eq!(r.note_refs[0].note_title.as_deref(), Some("4. 현금"));
    }

    #[test]
    fn a_lone_column_is_compared_only_when_its_heading_names_a_period() {
        let notes = note("4. 현금", &ENDS, &[&["현금", "1,000", "900"]]);
        let run = |heading: &str| foot(&with_notes(&["과 목", "주 석", heading], &[&["현금", "4", "1,000"]], &notes));
        for heading in ["당 기", "제 5 기"] {
            let r = run(heading);
            assert_eq!((references(&r.note_refs), r.candidates.len()), (vec![(2, 4, Found)], 1), "{heading}");
        }
        let r = run("자본금");
        assert_eq!((references(&r.note_refs), r.candidates.len()), (vec![(2, 4, NotCompared)], 0));
        // The prior period's column never matches the current figure.
        assert_eq!(references(&run("전 기").note_refs), [(2, 4, NotFound)]);
    }

    #[test]
    fn lines_without_figures_name_notes_too() {
        let notes = note("4. 현금", &ENDS, &[&["현금", "1,000", "900"]]);
        let r = foot(&with_notes(&PERIODS, &[&["영업활동", "4,9", "", ""], &["현금", "4", "1,000", "900"]], &notes));
        assert_eq!(references(&r.note_refs), [(2, 4, NotCompared), (2, 9, Missing), (3, 4, Found)]);
        let r = foot(&with_notes(&PERIODS, &[&["현금", "4,9", "", ""]], &notes));
        assert_eq!(references(&r.note_refs), [(2, 4, NotCompared), (2, 9, Missing)]);
    }

    #[test]
    fn a_note_in_an_incomparable_unit_confirms_nothing() {
        let dollars = format!("<P>4. 외화</P><P>(단위: USD)</P>{}", table(&ENDS, &[&["현금", "100", "80"]]));
        let notes = [dollars, note("5. 현금", &ENDS, &[&["현금", "100", "80"]])].concat();
        let r = foot(&with_notes(&PERIODS, &[&["현금", "4", "100", "80"]], &notes));
        assert_eq!(references(&r.note_refs), [(2, 4, NotCompared)]);
        assert_eq!(references(&r.uncited), [(2, 5, Found)]);
        assert_eq!(r.counts.needs_judgment, 2, "the raw figures are still offered for judgment");
    }

    #[test]
    fn a_note_showing_a_line_that_does_not_name_it_is_uncited() {
        let notes = [
            note("4. 현금", &ENDS, &[&["현금", "1,000", "900"]]),
            note("5. 매출채권", &ENDS, &[&["매출채권", "500", "400"], &["미수금", "80", "60"]]),
        ]
        .concat();
        let uncited = |rows: &[&[&str]]| references(&foot(&with_notes(&PERIODS, rows, &notes)).uncited);
        let cash: &[&str] = &["현금", "4", "1,000", "900"];
        // No note named, and the wrong one named.
        assert_eq!(uncited(&[cash, &["매출채권", "", "500", "400"]]), [(3, 5, Found)]);
        assert_eq!(uncited(&[cash, &["매출채권", "4", "500", "400"]]), [(3, 5, Found)]);
        // One amount only, another name, or a named note that shows it: nothing to suggest.
        assert!(uncited(&[cash, &["매출채권", "", "500", "401"]]).is_empty());
        assert!(uncited(&[cash, &["재고자산", "", "500", "400"]]).is_empty());
        assert!(uncited(&[cash]).is_empty());
        // A statement that names no note does not use references.
        assert!(uncited(&[&["매출채권", "", "500", "400"]]).is_empty());
    }

    #[test]
    fn one_note_cell_cannot_confirm_both_periods() {
        let r = foot(&statement_and_note(("100", "100"), ("구분A", "구분B"), ("100", "-")));
        assert!(cross(&r).is_empty());
        assert_eq!(r.candidates.len(), 2, "equal amounts found in one cell stay candidates");
        assert_eq!(references(&r.note_refs), [(2, 4, Partial)]);
    }

    #[test]
    fn prior_closings_pair_only_within_a_section_and_skip_interim_partners() {
        let movement = |rows: &[&[&str]]| table(&["구 분", "기초", "취득", "기말"], rows);
        // Note 5's current table and note 6's prior table share a shape: not a pair.
        let d = doc(&format!(
            "<SECTION-1><TITLE>주 석</TITLE><P>5. 유형자산</P><P>(1) 당기</P><P>(단위: 원)</P>{}\
             <P>6. 투자부동산</P><P>(1) 전기</P><P>(단위: 원)</P>{}</SECTION-1>",
            movement(&[&["토지", "100", "10", "110"]]),
            movement(&[&["토지", "90", "5", "95"]]),
        ));
        assert!(cross(&foot(&d)).iter().all(|(id, _)| !id.starts_with("x:T1.")), "{:?}", cross(&foot(&d)));
        // A prior interim table between the current table and its year-end partner is passed over.
        let d = doc(&format!(
            "<P>유형자산의 변동내역은 다음과 같습니다.</P><P>(1) 당기</P><P>(단위: 원)</P>{}<P>(2) 전반기</P><P>(단위: 원)</P>{}<P>(3) 전기</P><P>(단위: 원)</P>{}",
            movement(&[&["토지", "100", "10", "110"]]),
            movement(&[&["토지", "90", "5", "95"]]),
            movement(&[&["토지", "90", "10", "100"]]),
        ));
        let paired: Vec<(String, Status)> = cross(&foot(&d)).into_iter().filter(|(id, _)| !id.contains('/')).collect();
        assert_eq!(paired, [("x:T1.R2.C2".to_owned(), Status::Pass)]);
    }

    #[test]
    fn two_schedules_of_one_note_are_not_paired() {
        // One note: a current 취득원가 schedule and a prior 상각누계액 schedule
        // share columns and a 토지 row but not their description.
        let movement = |rows: &[&[&str]]| table(&["구 분", "기초", "증가", "기말"], rows);
        let d = doc(&format!(
            "<P>취득원가의 변동</P><P>(1) 당기</P><P>(단위: 원)</P>{}<P>상각누계액의 변동</P><P>(2) 전기</P><P>(단위: 원)</P>{}",
            movement(&[&["토지", "100", "10", "110"]]),
            movement(&[&["토지", "40", "5", "45"]]),
        ));
        assert!(cross(&foot(&d)).is_empty(), "{:?}", cross(&foot(&d)));
    }

    #[test]
    fn schedule_names_in_period_captions_keep_schedules_apart() {
        // One note heading, then 당기 취득원가 and 전기 상각누계액: not one schedule.
        let movement = |rows: &[&[&str]]| table(&["구 분", "기초", "증가", "기말"], rows);
        let d = doc(&format!(
            "<P>유형자산</P><P>(1) 당기 취득원가</P><P>(단위: 원)</P>{}<P>(2) 전기 상각누계액</P><P>(단위: 원)</P>{}",
            movement(&[&["토지", "100", "10", "110"]]),
            movement(&[&["토지", "40", "5", "45"]]),
        ));
        assert!(cross(&foot(&d)).is_empty(), "{:?}", cross(&foot(&d)));
        // The same schedule in both captions still pairs.
        let d = doc(&format!(
            "<P>유형자산</P><P>(1) 당기 취득원가</P><P>(단위: 원)</P>{}<P>(2) 전기 취득원가</P><P>(단위: 원)</P>{}",
            movement(&[&["토지", "100", "10", "110"]]),
            movement(&[&["토지", "90", "10", "100"]]),
        ));
        assert_eq!(cross(&foot(&d)), [("x:T1.R2.C2".to_owned(), Status::Pass)]);
    }

    #[test]
    fn a_pair_needs_each_table_to_be_the_other_s_only_fit() {
        // Two current tables before one prior table: the prior table fits both.
        let movement = |rows: &[&[&str]]| table(&["구 분", "기초", "증가", "기말"], rows);
        let d = doc(&format!(
            "<P>유형자산</P><P>(1) 당기 취득원가</P><P>(단위: 원)</P>{}<P>(1) 당기 취득원가</P><P>(단위: 원)</P>{}<P>(2) 전기 취득원가</P><P>(단위: 원)</P>{}",
            movement(&[&["토지", "100", "10", "110"]]),
            movement(&[&["토지", "100", "10", "110"]]),
            movement(&[&["토지", "90", "10", "100"]]),
        ));
        assert!(cross(&foot(&d)).is_empty(), "{:?}", cross(&foot(&d)));
    }

    #[test]
    fn a_distinct_pair_is_found_when_the_best_hits_coincide() {
        // Both periods are 100; one note row holds 100 twice in different rows' cells.
        let r = foot(&statement_and_note(("100", "100"), ("구분A", "구분B"), ("100", "-")));
        assert_eq!(r.candidates.len(), 2);
        let d = doc(&format!(
            "<SECTION-1><TITLE>재 무 제 표</TITLE><TABLE><COLGROUP><COL/></COLGROUP><TBODY><TR><TD>재 무 상 태 표</TD></TR></TBODY></TABLE><P>(단위: 원)</P>{}</SECTION-1>             <SECTION-1><TITLE>주 석</TITLE><P>4. 현금</P><P>(단위: 원)</P>{}</SECTION-1>",
            table(&["과 목", "주 석", "당 기", "전 기"], &[&["현금", "4", "100", "100"]]),
            table(&["구 분", "금액"], &[&["현금", "100"], &["합 계", "100"]]),
        ));
        let r = foot(&d);
        let notes: Vec<(String, Status)> = cross(&r).into_iter().filter(|(id, _)| id.contains('/')).collect();
        assert_eq!(notes.len(), 2, "two distinct cells confirm the two periods: {:?} {:?}", notes, r.candidates);
        assert_eq!(references(&r.note_refs), [(2, 4, Found)]);
    }

    #[test]
    fn paired_movement_tables_open_with_the_prior_closing() {
        let movement = |rows: &[&[&str]]| table(&["구 분", "기초", "취득", "기말"], rows);
        let d = doc(&format!(
            "<P>유형자산의 변동내역은 다음과 같습니다.</P><P>(1) 당기</P><P>(단위: 원)</P>{}<P>(2) 전기</P><P>(단위: 원)</P>{}<P>분기 중 변동내역은 다음과 같습니다.</P><P>(1) 당분기</P><P>(단위: 원)</P>{}<P>(2) 전분기</P><P>(단위: 원)</P>{}",
            movement(&[&["토지", "100", "10", "110"], &["건물", "50", "5", "55"]]),
            movement(&[&["토지", "90", "10", "100"], &["건물", "40", "5", "45"]]),
            movement(&[&["토지", "100", "10", "110"]]),
            movement(&[&["토지", "95", "5", "100"]]),
        ));
        let r = foot(&d);
        let prior: Vec<(String, Status)> = cross(&r).into_iter().filter(|(id, _)| !id.contains('/')).collect();
        assert_eq!(
            prior,
            [("x:T1.R2.C2".to_owned(), Status::Pass), ("x:T1.R3.C2".to_owned(), Status::Fail)],
            "a prior interim period's closing is not compared"
        );
        let building = &r.checks.iter().find(|c| c.id == "x:T1.R3.C2").unwrap();
        assert_eq!((building.terms[0].table, building.terms[0].rows.0, building.terms[0].cols.0), (2, 3, 4));
        assert_eq!(building.difference, Some(5.0));
    }

    #[test]
    fn two_unnamed_columns_of_a_note_are_items_not_periods() {
        let d = doc(&format!(
            "<P>(단위: 원)</P>{}",
            table(
                &["구 분", "판매보증충당부채", "소송충당부채"],
                &[&["기초", "100", "200"], &["전입", "10", "20"], &["기말", "110", "220"]]
            ),
        ));
        assert!(cross(&foot(&d)).is_empty());
    }

    #[test]
    fn a_repeated_label_is_not_paired_across_tables() {
        let movement = |land: &str| {
            table(
                &["구 분", "기초", "취득", "기말"],
                &[
                    &["토지", land, "10", "110"],
                    &["소계", "30", "0", "30"],
                    &["특허권", "5", "0", "5"],
                    &["소계", "150", "0", "150"],
                ],
            )
        };
        let d = doc(&format!(
            "<P>유형자산의 변동내역은 다음과 같습니다.</P><P>(1) 당기</P><P>(단위: 원)</P>{}<P>(2) 전기</P><P>(단위: 원)</P>{}",
            movement("110"),
            movement("100"),
        ));
        // 토지 and 특허권 pair; neither 소계 does, though each would match one.
        let paired: Vec<(String, Status)> = cross(&foot(&d)).into_iter().filter(|(id, _)| !id.contains('/')).collect();
        assert_eq!(paired, [("x:T1.R2.C2".to_owned(), Status::Pass), ("x:T1.R4.C2".to_owned(), Status::Pass)]);
    }
}
