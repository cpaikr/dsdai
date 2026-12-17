# Design: the comparison report

The system has one surface: the HTML report `dsd compare --format html` writes,
from [html.rs](crates/dsd/src/compare/html.rs) with its
[stylesheet](crates/dsd/src/compare/html/report.css) and
[script](crates/dsd/src/compare/html/report.js). Its reader is an auditor at a
desk, checking a draft against the filed report or one revision against the next.

It follows "Numbered Changes", the theme of cpaikr's pptdif report (its
`DESIGN.md` owns the shared values), meant for the xldif report too, so that one
reviewer reads all three the same way: a white page, a pale blue panel of
switches, list, and keys, one cobalt accent, a number tag per change, a card
with both values, a search, and the same keys. Each report keeps its own
document view. Take a change to the shared parts to those reports too. This file
records what is shared only as far as it binds here, and what is dsd's own.
Values live in the stylesheet.

## Rules

- **One number per change.** A change has one number, the same in both panes,
  in the stepper, and on its card. Numbers count the changes shown, so hiding
  표기 differences renumbers the rest.
- **Tone is status.** Cobalt changed, green added, red removed, violet moved, and
  slate for 표기 (the same content written differently); never which side a
  thing is on. Cobalt also says "you are here": the current row in the list,
  switches that are on, focus. Yellow is search and nothing else.
- **Not by colour alone.** Added has a solid line, removed a hatch, moved a
  dashed line, 표기 a dotted one; a changed number is bold and a changed text has
  its characters marked.
- **Unchanged recedes.** Sections without changes are faint and regular weight
  in the list and in the panes; a run of them is one line in the list.
- **The documents are the change list.** Every change is marked where it sits.
  The panel lists sections only, never changes, and holds the switches and keys.
- **Flat and quiet.** Thin rules, no shadows but the card's, two weights (400
  and 600) in the report's own words, tabular figures; the documents keep
  their own bold, as does a changed number's cue. Two motions: the current
  change's ring closes in, and switches slide, neither under
  `prefers-reduced-motion`.
- **One offline file.** System fonts, inline style and script, nothing fetched.
  Labels are in Korean; document text is shown as written. Ranges read `6 ~ 7`,
  an empty value `(없음)`, with no dashes in the report's own words.

## dsd's own

- **DART's page.** Column widths, row heights, and `USERMARK` fonts are DART
  Editor's. A pane narrower than the page shows it smaller, down to 80%, before it
  scrolls sideways; hiding the panel (`B`) gives the panes its width.
- **Line for line.** Items, and rows inside a table pair, stand at the same height
  in both panes, which scroll together. What only one side has faces a hatched
  gap. A moved row stays where each document has it, with a gap opposite both
  places.
- **Number tags in a gutter.** A paragraph's tag sits left of it. A table has one
  tag for all its changes, after its `T3` name; its rows and cells show their own
  only while hovered or current.
- **Card.** Both values, or long texts woven into one with unchanged stretches
  folded; 차이 and 증감률 for numbers; and the place in `dsd` coordinates
  (`T3 R5C2`), which a reader can quote to an agent. Stepping opens it at the
  later document's mark, since it reads as the change's result; the earlier
  one's only when the reader clicked there or only it has the change.
- **Search.** Paragraphs and cells of both documents, unchanged ones too, so a
  figure left behind in the later document shows up; commas in figures and case
  do not matter. It can be limited to changed text, and the changes-only view
  waits while it looks everywhere.
- **Change map.** A strip at the right edge shows every change along the document
  and what is on screen, since reports run to hundreds of screens.
