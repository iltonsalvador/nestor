# Nestor

[![Release](https://img.shields.io/github/v/release/iltonsalvador/nestor)](https://github.com/iltonsalvador/nestor/releases)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](LICENSE)

**A desktop editor for nested data: master-detail records in a single spreadsheet-like grid.**

Spreadsheets spread one-to-many relationships across several sheets and glue them back together with lookups. Nestor keeps everything in one place: each record is a horizontal band, and related blocks (for example *Order*, *Items* and *Payment*) sit side by side, with child collections independent of each other.

![Nestor showing an Order with its Items and Payment blocks](docs/screenshot.png)

> **Status:** under development. The current version is local and single-user.

## Why Nestor

- You work with data that is naturally hierarchical (orders and items, projects and tasks, assets and maintenance records) and flat sheets get in the way.
- You still want the spreadsheet feel: direct editing, filters, sorting, totals, keyboard navigation.
- You need to move data in and out of Excel, ODS, CSV or JSON without rebuilding the hierarchy by hand every time.

## Download

Prebuilt binaries for **Linux** and **Windows** are available on the [Releases page](https://github.com/iltonsalvador/nestor/releases). Each one is a single executable: UI toolkit, SQLite and other libraries are bundled, so there is nothing to install and no conflict with system library versions.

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

## Features

**Grid**

- **Unlimited nesting**: no limit on levels, columns or items.
- **Spreadsheet-style layout**: color-coded record bands; headers, labels and filters stay visible while scrolling vertically.
- **Collapsible blocks**: collapse or expand each block, collapse all, expand all, or show up to level X.

**Editing**

- **Direct editing**: typing on a focused cell overwrites its content. Arrow-key navigation follows the visually aligned cell, not the logical data order.
- **Per-column formatting**, with the option to give any single cell its own formatting.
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
- **Fallback chain**: the detected OS font (`.ttf`, `.otf`, or indexed `.ttc`, capped at 20 MiB and loaded strictly from disk into memory without copying or redistributing system fonts) leads the `Proportional` family, followed immediately by bundled **Liberation Sans & Liberation Mono** (`SIL OFL 1.1`) so UI symbols and icons remain covered, plus optional OS CJK fallback (`zh-CN`). Monospace formatting, tests, and `--bench` always remain deterministic with the bundled fonts.
- You can switch live (without restarting) between the system UI font and the embedded font in the ribbon's **More (`⋯`)** menu, or force `"font_source": "embedded"` in `settings.json`.

**Interchange** (Excel, ODS, CSV/TSV, JSON): see [Import and export](#import-and-export).

## Import and export

### Import

A multi-step **Import Wizard** supports three modes: `New file`, `Append to current block` and `Merge/Update` by key.

- Automatic type and format detection.
- N-level hierarchy building from multiple sheets or tables (`ListObject`).
- Formula preservation policies and orphan handling.
- Dirty-sheet cleanup: merged cells, offset or double headers, total rows, hidden rows and columns, leading zeros.
- **Column uniqueness rules** (`None`, `Warn`, `Reject`; per block or per parent), used in merge key matching and export preflight.
- **Reimport profiles and history**, stored inside the `.eda` file, with pre-import backups, visual change highlights and CSV validation/diff exports.
- Clipboard tabular import, block import between `.eda` files, and drag-and-drop dispatching.

### Export

- **Excel (`.xlsx`)** with styled tables and hierarchical parent link columns (`uid`, unique keys or sequential IDs).
- Preflight checks, formula-injection sanitization and XML escaping.
- Constant-memory streaming mode for large workbooks.

### Headless import

Run a saved import profile from the command line, for example in a scheduled job:

```bash
nestor --import-profile <profile-name> --source <file.xlsx> <document.eda>
```

## File format (`.eda`)

Documents are SQLite databases (`.eda` format v5) that separate:

- **Schema**: blocks (with a single root block), columns (types, formulas, uniqueness rules) and column groups.
- **Data**: nested records with stable `uuid` / `slotmap` identities.
- **Special metadata and formatting**: sparse per-cell overrides and custom formats.
- **Import metadata**: saved import/reimport profiles and import history logs.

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
