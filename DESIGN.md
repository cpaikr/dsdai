# Design: the comparison report

The system has one surface: the HTML report `dsd compare --format html` writes,
from [html.rs](crates/dsd/src/compare/html.rs) with its
[stylesheet](crates/dsd/src/compare/html/report.css) and
[script](crates/dsd/src/compare/html/report.js). Its reader is an auditor at a
desk, checking a draft against the filed report or one revision against the next.

It follows "The Metro Sign", the design of cpaikr's pptdif and xldif reports, so
that one reviewer reads all three the same way: a navy sign band, sections drawn
as a metro line, four status colours, a pinned tooltip, and the same keys. Take a
change to the shared parts to those reports too. This file records what is shared
only as far as it binds here, and what is dsd's own. Values live in the stylesheet.

## Rules

- **Colour is status.** Orange changed, green added, red removed, blue moved, and
  nothing else, never which side a thing is on. Each has a second cue: a hatch for
  removed and moved, a ring or square station.
- **Navy is "you are here".** The band, the current change's outline, the current
  station, and the map's viewport.
- **The documents are the change list.** Every change is marked where it sits,
  numbered once across the report, and stepped through one by one. Details are in
  the tooltip; there is no panel or table of changes beside the documents.
- **One motion.** The current change's outline settles into place, and not under
  `prefers-reduced-motion`.
- **One offline file.** System fonts, inline style and script, nothing fetched.
  Labels are in Korean; document text is shown as written.

## dsd's own

- **DART's page.** Column widths, row heights, and `USERMARK` fonts are DART
  Editor's. A pane narrower than the page shows it smaller, down to 80%, before it
  scrolls sideways.
- **Line for line.** Items, and rows inside a table pair, stand at the same height
  in both panes. What only one side has faces a grey gap. A moved row stays where
  each document has it, with a gap opposite both places.
- **Cues by kind.** A changed number is bold and tinted as a whole cell; a changed
  text has its characters marked, with each figure in it marked whole; a 표기
  difference (the same content written differently) has a dashed outline and can be
  hidden with `F`.
- **Tooltip.** Both values, or long texts woven into one with unchanged stretches
  folded; 차이 and 증감률 for numbers; and the place in `dsd` coordinates
  (`T3 R5C2`), which a reader can quote to an agent.
- **Change map.** A strip at the right edge shows every change along the document
  and what is on screen, since reports run to hundreds of screens.
