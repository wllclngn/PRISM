//! A table laid out in lines: Each column as wide as its widest cell and no
//! narrower than it is told, its cells at its left edge or its right, and
//! each line trimmed at its end.

use std::iter::repeat_n;

/// How one column of a table stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Column {
    /// The spaces before it, the first column's being the table's indent.
    pub gap: usize,
    /// Its least width, which its header and its cells widen.
    pub least: usize,
    /// Whether its cells stand at its right edge.
    pub right: bool,
}

/// A column whose cells stand at its left edge.
pub const fn left(gap: usize, least: usize) -> Column {
    Column { gap, least, right: false }
}

/// A column whose cells stand at its right edge.
pub const fn right(gap: usize, least: usize) -> Column {
    Column { gap, least, right: true }
}

/// `rows` under `header` as `columns` set them, a line each: The header's
/// first, where it has one. A cell past the last column is left out.
pub fn laid<H: AsRef<str>, R: AsRef<[C]>, C: AsRef<str>>(columns: &[Column], header: &[H], rows: &[R]) -> Vec<String> {
    let mut lines: Vec<Vec<&str>> = Vec::with_capacity(rows.len() + 1);
    if !header.is_empty() {
        lines.push(header.iter().map(AsRef::as_ref).collect());
    }
    lines.extend(rows.iter().map(|row| row.as_ref().iter().map(AsRef::as_ref).collect::<Vec<&str>>()));
    let wide = |cell: &str| cell.chars().count();
    let widths: Vec<usize> =
        columns.iter().enumerate().map(|(c, column)| lines.iter().filter_map(|line| line.get(c)).map(|cell| wide(cell)).fold(column.least, usize::max)).collect();
    let line = |cells: &Vec<&str>| {
        let mut said = String::new();
        for ((cell, column), width) in cells.iter().zip(columns).zip(&widths) {
            let pad = width - wide(cell);
            let (before, after) = if column.right { (pad, 0) } else { (0, pad) };
            said.extend(repeat_n(' ', column.gap + before));
            said.push_str(cell);
            said.extend(repeat_n(' ', after));
        }
        said.trim_end().to_string()
    };
    lines.iter().map(line).collect()
}

/// A table as every report of PRISM's lays one out: The first column at the
/// left, 27 wide or as its longest label with two spaces after it, and
/// every other at the right, 10 wide or as its widest cell.
pub fn report<H: AsRef<str>, R: AsRef<[C]>, C: AsRef<str>>(header: &[H], rows: &[R]) -> Vec<String> {
    let column = |c: usize| match c {
        0 => left(0, 27),
        1 => right(2, 10),
        _ => right(1, 10),
    };
    laid(&(0..header.len()).map(column).collect::<Vec<_>>(), header, rows)
}

/// A table in plain columns: Each at the left, as wide as its widest cell
/// and two spaces from the one before it, every line after `indent` spaces.
pub fn plain<H: AsRef<str>, R: AsRef<[C]>, C: AsRef<str>>(header: &[H], rows: &[R], indent: usize) -> Vec<String> {
    let column = |c: usize| left(if c == 0 { indent } else { 2 }, 0);
    laid(&(0..header.len()).map(column).collect::<Vec<_>>(), header, rows)
}
