# Nestor

A desktop editor for **nested data** (master-detail) with a spreadsheet-like look and feel.

Instead of spreading relationships across multiple sheets, Nestor shows everything in a single grid: each record is a horizontal band, and related blocks (for example, *Order*, *Items* and *Payment*) sit side by side, with child collections independent of each other.

> **Status:** under development. The first version is local and single-user.

## Features

- **Unlimited nesting**: no limit on levels, columns or items.
- **Spreadsheet-style grid**: color-coded record bands; headers, labels and filters stay visible while scrolling vertically.
- **Collapsible blocks**: collapse/expand each block, collapse all, expand all, and show up to level X.
- **Filtering and sorting** on every column, with Excel-style dropdowns; an option to show or hide empty records (parents with no children matching the filter).
- **User-defined totals and subtotals** (count, sum, average, etc.).
- **Direct editing**: typing while a cell is focused overwrites its content; arrow-key navigation follows the visually aligned cell, not the logical data order.
- **Per-column formatting**, with the option to give any cell its own formatting.
- **Schema edited through the UI itself**: the schema/data separation is transparent to the user.
- **Excel, ODS, CSV/TSV & JSON interchange**:
  - **Multi-step Import Wizard** (`New file`, `Append to current block`, and `Merge/Update` by key) with automatic type/format detection, N-level multi-sheet/table (`ListObject`) hierarchy building, formula preservation policies, orphan handling, and dirty-sheet cleanup (merged cells, offset/double headers, total rows, hidden rows/columns, leading zeros).
  - **Column uniqueness rules** (`None`, `Warn`, `Reject`, per-block or per-parent) configurable per column and used during export preflight and merge key matching.
  - **Reimport profiles & history** persisted inside `.eda` (v5), with pre-import backups, visual change highlights, CSV validation/diff exports, clipboard tabular import, inter-`.eda` block import, and drag-and-drop dispatching.
  - **Excel Export** (`.xlsx`) with stylized tables, hierarchical parent link columns (`uid` / unique keys / sequential IDs), preflight checks, formula-injection sanitization, XML escaping, and constant-memory streaming mode for large workbooks.

## File format (`.eda`)

Documents are saved as SQLite databases (`.eda` format v5) separating:

- **schema**: blocks (with a single root block), columns (types, formulas, uniqueness rules), and column groups;
- **data**: nested records with stable `uuid` / `slotmap` identities;
- **special metadata & formatting**: sparse per-cell overrides and custom formats;
- **importation metadata**: saved import/reimport profiles and import history logs.

## Installation and usage

```bash
git clone https://github.com/iltonsalvador/nestor.git
cd nestor
cargo build --release
cargo run --package nestor-app -- --demo
```

Headless batch import using a saved profile:

```bash
nestor --import-profile <profile-name> --source <file.xlsx> <document.eda>
```

Target platforms: **Linux** (first) and **Windows**. Libraries (UI toolkit, SQLite, etc.) are bundled into a single executable to avoid conflicts with system library versions.

## Contributing

Contributions are welcome. Please open an issue to discuss larger changes before sending a pull request.

## License

[GPL-3.0-or-later](LICENSE)
