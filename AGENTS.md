# Repository instructions

## Scope

- This repository owns the `dsd` CLI for reading and surgically editing
  Korean DART Editor `.dsd` documents, and the `dart-dsd` agent skill that
  drives it. `crates/dsd` owns the format logic; `crates/dsd-cli` adapts it to
  the process contract, release checks, and upgrades. Keep `.dsd` semantics in
  the library.
- Edit [the skill source](skills/dart-dsd/SKILL.md), never generated
  copies. Keep observed format facts in
  [the format reference](skills/dart-dsd/references/format.md), in our own
  words and free of sample content.

See [README.md](README.md) for the CLI and [skill installation](README.md#agent-skill),
and [ARCHITECTURE.md](ARCHITECTURE.md) for the JSON contract and invariants.

## Confidentiality

- This repository is public. `fixtures/private/` holds real audit `.dsd` files
  and locally installed DART schemas; it is git-ignored and its contents, file
  names, sizes, and derived values must never be committed, quoted in docs,
  tests, or commit messages, or uploaded.
- Public tests and examples use only independently authored synthetic
  fixtures (`fixtures/public/`, built from `fixtures/public/sample/`).
- Do not copy DART XSD/DTD text or DART Editor form wording (insertion
  comments, library names) into the repository; describe behavior in our own
  words and use invented strings in fixtures.

## Working rules

- The process contract is a compatibility surface: one newline-terminated
  stdout document per invocation — a JSON envelope, except plain text for help,
  `--version`, and successful `--format text` views (failures are always
  JSON) — stable `error.code` values, and exit 0/1/2. Add
  fields additively; a breaking change needs a new `metadata.contract`.
- Never re-serialize XML or re-zip with a generic writer; edits splice byte
  ranges. A behavior change needs a test in `crates/dsd-cli/tests/cli.rs`
  against the public fixture or a variant of it.
- Treat an element as verified only after checking it on a real document;
  `OBSERVED_TAGS` and the format reference's coverage list must agree (a test
  enforces it).
- Keep the skill small: routing and universal rules in `SKILL.md`, task detail
  in its references, exact syntax in `dsd --help`. Keep `SKILL.md` frontmatter
  to `name` and `description`, link every reference directly from it, and
  keep bundled files inside the skill directory.

## Release

- Read [the release runbook](docs/release.md) before release work. Keep
  `Cargo.toml` authoritative for versions and `scripts/release-targets.json`
  for targets. Never push tags or dispatch Release during implementation.

## Validation

Run [`python scripts/check.py`](README.md#development) after changing the
CLI, skill, fixtures or release tooling. It includes a local smoke test
of the private corpus when present.
