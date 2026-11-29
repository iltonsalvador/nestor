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
- **Excel import** with a wizard, to create a new file or insert data into an existing structure; **export** to Excel, with each block as a separate table (child tables get a column with the parent's name to preserve the relationship).

## File format (`.eda`)

Documents are saved as `.eda`, an internal JSON format that separates:

- **schema**: the structure of blocks and columns;
- **data**: the nested records;
- **special metadata**: formatting and properties of cells that differ from what the schema defines. These cells carry a flag, and their metadata lives in a separate structure.

## Installation and usage

<!-- TODO: adjust to the current state of the repository -->

```bash
git clone https://github.com/iltonsalvador/nestor.git
cd nestor
# TODO: build/run commands
```

Target platforms: **Linux** (first) and **Windows**. Libraries (UI toolkit, SQLite, etc.) are bundled into a single executable to avoid conflicts with system library versions.

## Contributing

Contributions are welcome. Please open an issue to discuss larger changes before sending a pull request.

## License

[GPL-3.0-or-later](LICENSE)
