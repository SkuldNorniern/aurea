//! Auto-placement, CSS grid 8.5 with the default sparse row flow.

use super::Item;

/// Where an item landed, in cells.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Cell {
    pub(super) col: usize,
    pub(super) row: usize,
    pub(super) cols: usize,
    pub(super) rows: usize,
}

/// Which cells are taken, row by row.
#[derive(Clone, Debug, Default)]
pub(super) struct Taken {
    cols: usize,
    cells: Vec<bool>,
}

impl Taken {
    pub(super) const fn new() -> Self {
        Self {
            cols: 0,
            cells: Vec::new(),
        }
    }

    fn reset(&mut self, cols: usize) {
        self.cols = cols;
        self.cells.clear();
    }

    fn free(&self, cell: Cell) -> bool {
        (cell.row..cell.row + cell.rows).all(|row| {
            (cell.col..cell.col + cell.cols).all(|col| {
                !self
                    .cells
                    .get(row * self.cols + col)
                    .copied()
                    .unwrap_or(false)
            })
        })
    }

    fn take(&mut self, cell: Cell) {
        let end = (cell.row + cell.rows) * self.cols;
        if self.cells.len() < end {
            self.cells.resize(end, false);
        }
        for row in cell.row..cell.row + cell.rows {
            for col in cell.col..cell.col + cell.cols {
                self.cells[row * self.cols + col] = true;
            }
        }
    }
}

/// Fills `out` with each item's cells and returns the column and row counts, `declared` at least.
pub(super) fn place(
    items: &[Item],
    declared: (usize, usize),
    taken: &mut Taken,
    out: &mut Vec<Cell>,
) -> (usize, usize) {
    out.clear();
    let mut cols = declared.0.max(1);
    for item in items {
        cols = cols
            .max(item.cols.max(1))
            .max(item.col.map_or(0, |c| c + item.cols.max(1)));
    }
    taken.reset(cols);
    out.extend(items.iter().map(|item| Cell {
        col: item.col.unwrap_or(0),
        row: item.row.unwrap_or(0),
        cols: item.cols.max(1),
        rows: item.rows.max(1),
    }));
    for (cell, item) in out.iter().zip(items) {
        if item.col.is_some() && item.row.is_some() {
            taken.take(*cell);
        }
    }
    for (cell, item) in out.iter_mut().zip(items) {
        if item.col.is_none() && item.row.is_some() {
            first_free_column(cell, cols, taken);
        }
    }
    let (mut row, mut col) = (0, 0);
    for (cell, item) in out.iter_mut().zip(items) {
        if item.row.is_none() {
            flow(cell, item.col.is_some(), (&mut row, &mut col), cols, taken);
        }
    }
    let rows = out.iter().map(|c| c.row + c.rows).max().unwrap_or(0);
    (cols, rows.max(declared.1))
}

/// Puts a cell whose row is set in the first column its span fits, else in the first.
fn first_free_column(cell: &mut Cell, cols: usize, taken: &mut Taken) {
    cell.col = 0;
    while cell.col + cell.cols <= cols && !taken.free(*cell) {
        cell.col += 1;
    }
    if cell.col + cell.cols > cols {
        cell.col = 0;
    }
    taken.take(*cell);
}

/// Puts a cell at the cursor or past it, in the next free place; the cursor moves behind it.
fn flow(
    cell: &mut Cell,
    pinned_col: bool,
    (row, col): (&mut usize, &mut usize),
    cols: usize,
    taken: &mut Taken,
) {
    if !pinned_col {
        cell.col = *col;
    } else if cell.col < *col {
        *row += 1;
    }
    cell.row = *row;
    loop {
        if cell.col + cell.cols > cols {
            cell.col = if pinned_col { cell.col } else { 0 };
            cell.row += 1;
        } else if taken.free(*cell) {
            break;
        } else if pinned_col {
            cell.row += 1;
        } else {
            cell.col += 1;
        }
    }
    taken.take(*cell);
    *row = cell.row;
    *col = cell.col + cell.cols;
}
