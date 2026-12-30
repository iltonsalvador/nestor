# Nestor

[![Release](https://img.shields.io/github/v/release/iltonsalvador/nestor)](https://github.com/iltonsalvador/nestor/releases)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](LICENSE)

**Edit nested data like a spreadsheet, then share it as a dashboard.**

Spreadsheets scatter one-to-many relationships across sheets and glue them back with lookups. Nestor keeps them together: each record is a horizontal band, and its related blocks (*Order*, *Items*, *Payment*) sit side by side. Your data stays in a local file, with no server or account.

![Nestor showing an Order with its Items and Payment blocks](media/screenshot.png)

> **Status:** under development. Local and single-user.

## What you can do

- **Model hierarchies:** unlimited nesting, multiple tabs, and a schema you edit from the UI.
- **Work like in a spreadsheet:** direct editing, copy and paste, filters, sorting, totals, undo and keyboard navigation.
- **Calculate:** 66 Excel-style functions, including cross-block and cross-tab formulas.
- **Highlight:** conditional formatting and inline Gantt charts.
- **Exchange data:** Excel, ODS (import), CSV/TSV and JSON without rebuilding the hierarchy by hand.
- **Share results:** interactive dashboards exported as a single offline HTML file.

## Dashboards

Build a dashboard from one data tab, or combine several tabs in a dashboard tab. The editor opens in your browser and is served only on your own machine.

- **Components:** KPI cards, bar, line, area, combo, Pareto, S-curve, waterfall, pie/donut, scatter, bullet, gauge, treemap, heatmap, funnel, pivot table, nested table and Gantt.
- **Any level of the hierarchy:** bind a component to the root or to a child block, and group its values by parent fields without duplicating them.
- **Filtering:** list, date and number filters, click-to-filter, and explicit links between tabs.
- **Layout:** drag and resize on a 12-column grid, multiple pages, text and images.
- **Appearance:** color palettes, Office theme import, light and dark modes.
- **Sharing:** one read-only `.html` file that needs neither Nestor nor an internet connection.

**Privacy:** the exported file contains a copy of the data in the fields your dashboard uses, not the other fields, formulas or unused tabs. Anyone who receives the file can read that data. Before writing the file, the export preflight dialog lists the included tabs, fields, estimated size breakdown and any hidden filtered records that will be included.

**Browser support (0.5.1):** the dashboard editor and exported offline HTML have been validated and accepted **only on Linux with Brave**. Windows, Edge, Chrome, Chromium, Firefox, Flatpak and Snap have not been validated for this release.

**Known deferrals in 0.5.1:**
- Simple flat Top-N ranking table (`DEF-14` / §8.3) is deferred to a future release (Nested Table and Pivot Table already support conditional formatting and inline data bars).
- Chained cross-sheet filter propagation (`A↔B↔C`) is deferred (direct `A↔B` links with field type validation are supported).
- Legacy test `aceite_cdp_03` is deferred; its unique coverage (Office themes, image sanitization, 5 locales, 1k/10k live latency) is covered by `phase1_defects_and_cdp03_replacement_e2e`.

## Installation

Download from the [Releases page](https://github.com/iltonsalvador/nestor/releases) and verify with `SHA256SUMS.txt`.

| Platform | File |
| --- | --- |
| Windows installer | `nestor-vX.Y.Z-x86_64-windows-setup.exe` |
| Debian / Ubuntu | `nestor_X.Y.Z_amd64.deb` |
| Linux portable | `nestor-vX.Y.Z-x86_64-linux.tar.gz` |
| Windows portable | `nestor-vX.Y.Z-x86_64-windows.zip` |

## Quick start

```bash
nestor                  # new document
nestor my-data.eda      # open a document
nestor --lang pt-BR     # en, pt-BR, es, fr, zh-CN
nestor --help           # all options
```

## Import and export

| Format | Import | Export |
| --- | --- | --- |
| Excel | `.xlsx`, `.xlsm` | `.xlsx` |
| ODS | Yes | No |
| CSV / TSV | Yes | CSV, one file per block |
| JSON | Yes | Full hierarchy |
| Dashboard | No | Standalone `.html` |

The import wizard creates a new file, appends to the current one or merges by key. Legacy `.xls` and password-protected workbooks are not supported. Cell styling, conditional formatting and charts are not exported to `.xlsx`.

Saved import profiles can also run headless:

```bash
nestor --import-profile <profile> --source <file.xlsx> [--sheet <tab>] <document.eda>
```

## File format

`.eda` files are SQLite databases (format v7), with a recovery journal for crashes.

- **Version 1–6 files** are not modified. Convert v6 files with `python3 tools/convert_eda_v6_to_v7.py <old.eda> <new.eda>`.
- **Dashboards in the old format** are not loaded. Your data opens normally and Nestor warns you. The file on disk changes only if you save.

## Building from source

Requires a recent stable [Rust toolchain](https://rustup.rs). Node.js is not needed to build.

```bash
git clone https://github.com/iltonsalvador/nestor.git
cd nestor
cargo build --release
cargo run --release -p nestor
```

Checks:

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check
cargo audit
```

## Contributing

Contributions are welcome. Please open an issue to discuss larger changes before sending a pull request.

## License

[GPL-3.0-or-later](LICENSE). The dashboard viewer (`viewer.js` and `viewer.css`) is MIT-licensed. Dashboards with charts embed [Apache ECharts](https://echarts.apache.org) (Apache-2.0).
