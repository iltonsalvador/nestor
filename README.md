# Nestor

[![Release](https://img.shields.io/github/v/release/iltonsalvador/nestor)](https://github.com/iltonsalvador/nestor/releases)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](LICENSE)

**A desktop editor for nested data: master-detail records in a single spreadsheet-like grid.**

Spreadsheets spread one-to-many relationships across several sheets and glue them back together with lookups. Nestor keeps everything in one place: each record is a horizontal band, and related blocks (for example *Order*, *Items* and *Payment*) sit side by side, with child collections independent of each other.

![Nestor showing an Order with its Items and Payment blocks](media/screenshot.png)

> **Status:** under development. The current version is local and single-user.

## Why Nestor

- You work with data that is naturally hierarchical (orders and items, projects and tasks, assets and maintenance records) and flat sheets get in the way.
- You still want the spreadsheet feel: direct editing, filters, sorting, totals, keyboard navigation.
- You need to move data between Nestor and Excel (`.xlsx`/`.xlsm`), ODS (import), CSV/TSV or JSON without rebuilding the hierarchy by hand every time.

## Download & Installation

Prebuilt installers and portable packages for **Linux** and **Windows** are available on the [Releases page](https://github.com/iltonsalvador/nestor/releases), along with `SHA256SUMS.txt`:

- **Windows installer (`nestor-vX.Y.Z-x86_64-windows-setup.exe`)**: Inno Setup installer (supports per-user install without admin rights or system-wide install, Start Menu and optional Desktop shortcuts, `.eda` file association, and clean uninstall).
- **Debian / Ubuntu package (`nestor_X.Y.Z_amd64.deb`)**: installs `/usr/bin/nestor`, desktop launcher, `hicolor` icons, and `application/x-nestor-eda` MIME registration for `.eda` files (`sudo apt install ./nestor_X.Y.Z_amd64.deb`).
- **Portable archives (`nestor-vX.Y.Z-x86_64-linux.tar.gz` / `nestor-vX.Y.Z-x86_64-windows.zip`)**: self-contained single executable with UI toolkit, SQLite and fonts bundled — extract and run with no installation required.

## Quick start

Launch Nestor to start with an empty document:

```bash
nestor
```

Or launch in a specific language (`en`, `pt-BR`, `es`, `fr`, `zh-CN`):

```bash
nestor --lang es
```

Or open an existing document:

```bash
nestor my-data.eda
```

Other CLI flags:

- `--help` / `-h` — show CLI usage.
- `--version` / `-V` — print version.
- `--native-decorations` — use native OS window decorations for this session.
- `--bench` — run the built-in performance benchmark suite (1k / 10k / 100k roots, embedded fonts).
- `--dev-gallery` — open the UI component gallery.
- `--export-icons <dir>` — export application icons (`PNG` + `nestor.ico`) used by packaging scripts.

## Features

**Grid**

- **Unlimited nesting**: no limit on levels, columns or items.
- **Spreadsheet-style layout**: color-coded record bands; headers, labels and filters stay visible while scrolling vertically.
- **Collapsible blocks**: collapse or expand each block, collapse all, expand all, or show up to level X.

**Editing**

- **Direct editing & Excel-style auto-formatting**: typing on a focused cell overwrites its content; abbreviated dates (`25/8`), times/durations, percentages (`25%`), fractions, accounting negatives, and currency inputs auto-adjust cleanly to the active column/cell format, with first-entry type inference on newly created columns and on-demand *"Interpret type and format"*. Arrow-key navigation follows the visually aligned cell, not the logical data order.
- **Unified Copy / Cut / Paste**: `Ctrl+C`, `Ctrl+X` (deferred cut with dashed source border), `Ctrl+V`, and Paste Special (*Values only* `Ctrl+Shift+V`, *Formulas only*, *Formatting only*) across cells, multi-level ranges, rows (with hidden descendants), and columns — writing typed Excel/LibreOffice-compatible TSV alongside a rich internal clipboard, with pre-paste type validation and single-step Undo.
- **Per-column formatting**, with the option to give any single cell its own formatting (full Excel-style font styling: font family with search, recently used fonts and missing-font indicator, editable font size, bold, italic, single/double underline, strikethrough, superscript/subscript, text/fill colors, alignment, and custom formats).
- **Conditional formatting & inline charts**: per-column conditional formatting (`Entire block` or `Within parent` statistical scope: highlight rules, 2-/3-color scales, solid/gradient data bars / fill sparklines with per-cell ignore override, and vector icon sets) plus **sibling Gantt charts** drawn to the right of any block on a common horizontal scale (`Within parent` or `Entire block`, customizable completed/remaining/0% colors, live updates on edits, no date axis).
- **Schema edited through the UI**: the schema/data separation is transparent to you.

**Analysis**

- **Formulas**: 66 Excel-style functions with live evaluation, autocomplete, `F1` help, and cross-block scoping (`ALL` and `ALL_PARENT` for sibling branches under the same parent).
- **Filtering and sorting** on every column, with Excel-style dropdowns, plus an option to show or hide empty records (parents with no children matching the filter).
- **User-defined totals and subtotals** (count, sum, average, etc.).

**Languages**

- Available in **English (`en`)**, **Portuguese — Brazil (`pt-BR`)**, **Spanish (`es`)**, **French (`fr`)**, and **Simplified Chinese (`zh-CN`)**, with automatic fallback to English.
- Formula function names, separators (`,` / `;`), and error codes adapt to the active language, while formulas are stored canonically so switching languages never breaks documents.
- **Automatic OS CJK font fallback** paired with bundled **Liberation Sans & Liberation Mono** (`SIL OFL 1.1`) fonts for crisp Latin/CJK rendering without `epaint` default fonts.

**Fonts**

- By default (`"font_source": "system"`), Nestor detects the OS default interface font on startup (GNOME, KDE, GTK, or Xfce via desktop config + `fc-match` with timeout on Linux; `SPI_GETNONCLIENTMETRICS` + Registry lookup on Windows) in a background thread so the window opens immediately without blocking.
- **Fallback chain**: the detected OS font (`.ttf`, `.otf`, `.ttc`, or `.otc`, capped at 20 MiB and loaded strictly from disk into memory without copying or redistributing system fonts) leads the `Proportional` family, followed immediately by bundled **Liberation Sans & Liberation Mono** (`SIL OFL 1.1`) so UI symbols and icons remain covered, plus optional OS CJK fallback (`zh-CN`). Monospace formatting, tests, and `--bench` always remain deterministic with the bundled fonts.
- You can switch live (without restarting) between the system UI font and the embedded font in the ribbon's **More (`⋯`)** menu, or force `"font_source": "embedded"` in `settings.json`.

**Interchange** (Excel, ODS, CSV/TSV, JSON): see [Import and export](#import-and-export).

## Import and export

### Import

A multi-step **Import Wizard** supports three modes: `New file`, `Current file (append)` (single or multi-block) and `Merge with current file` by key, reading `.xlsx`, `.xlsm` and `.ods` (legacy `.xls` and password-protected workbooks are explicitly rejected).

- Automatic type and format detection.
- N-level hierarchy building from multiple sheets or tables (`ListObject`).
- Formula preservation policies and orphan handling.
- Dirty-sheet cleanup (`.xlsx`): merged cells, offset or double headers, total rows, hidden rows and columns, leading zeros.
- **Column uniqueness rules** (`None`, `Warn`, `Enforce unique`; `Entire block` or `Within parent`), used in editing, merge key matching and export preflight.
- **Reimport profiles and history**, stored inside the `.eda` file, with pre-import backups (mandatory before destructive delete merges), visual change highlights and CSV validation/diff exports.
- Clipboard tabular import, block import between `.eda` files, CSV/TSV/JSON import, and drag-and-drop dispatching.

### Export

- **Excel (`.xlsx`)** with structured tables (`ListObject`) and hierarchical parent link columns (`uid`, unique keys or sequential IDs), preflight checks, XML escaping, and constant-memory streaming mode for large workbooks. *(Cell font styling, conditional formatting, and charts are intentionally kept inside `.eda` and are not exported to `.xlsx`.)*
- **JSON** preserving the full nested hierarchy (entire document or visible records only).
- **CSV** per block (configurable `;` or `,` delimiter, entire block or visible records only, warning about omitted related blocks).

### Headless import

Run a saved import profile from the command line, for example in a scheduled job:

```bash
nestor --import-profile <profile-name> --source <file.xlsx> <document.eda>
```

## File format (`.eda`)

Documents are compact SQLite databases (`.eda` format v6, migrating v1–v5 automatically with non-destructive `.v<N>.bak` backups) that separate:

- **Schema**: blocks (with a single root block), columns (types, formulas, uniqueness rules), column groups, custom formats, conditional formatting rules, and block charts (`block_charts`).
- **Data**: nested records with compact integer surrogate keys and stable 16-byte binary UUIDs (`WITHOUT ROWID` cell tables, binary scalar encodings, and deduplicated `format_pool`), indexed in memory with `SlotMap` + `FieldMap`.
- **View & formatting**: saved views (`default` view state: filters, sorts, aggregations, collapsed blocks/groups, widths/heights, hidden rows) and sparse per-cell formats/overrides.
- **Extensibility & reliability**: `document_meta` + `document_capabilities` (`min_reader_version`/`min_writer_version`), saved import/reimport profiles and import history logs, append-only `.recovery.oplog` crash-recovery journal (CRC32-checked), asynchronous save/save-as/large-file open, and cross-platform stale-lock detection (Linux & Windows).

Because it is plain SQLite, you can inspect a document with any SQLite client.

## Building from source

Requires a recent stable [Rust toolchain](https://rustup.rs).

```bash
git clone https://github.com/iltonsalvador/nestor.git
cd nestor
cargo build --release
cargo run --release -p nestor
```

Run the tests and supply-chain checks:

```bash
cargo test --workspace
cargo deny check
cargo audit
```

Target platforms: **Linux** (first) and **Windows**.

## Contributing

Contributions are welcome. Please open an issue to discuss larger changes before sending a pull request.

## License

[GPL-3.0-or-later](LICENSE)
