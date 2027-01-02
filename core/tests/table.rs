use prism_core::table::{laid, left, plain, report, right};

fn rows<const N: usize>(rows: &[[&str; N]]) -> Vec<Vec<String>> {
    rows.iter().map(|row| row.iter().map(|cell| cell.to_string()).collect()).collect()
}

#[test]
fn plain_columns_are_as_wide_as_their_widest_cells_two_spaces_apart_and_each_line_is_trimmed() {
    assert_eq!(plain(&["a", "bb"], &rows(&[["xxx", "y"], ["z", ""]]), 2), ["  a    bb", "  xxx  y", "  z"]);
    assert_eq!(plain(&["NEXT", "JOB"], &rows(&[["1", "build"], ["box", "a-long-job"]]), 0), ["NEXT  JOB", "1     build", "box   a-long-job"]);
    assert_eq!(plain(&["a", "b"], &rows::<2>(&[]), 4), ["    a  b"]);
}

#[test]
fn a_report_s_table_is_as_wide_as_its_longest_name_and_its_widest_cell() {
    let long = "a-project-of-a-long-name:its-step";
    let wide = [[long.to_string(), "a wide verdict".to_string()], ["b".to_string(), "PASS".to_string()]];
    let line = |name: &str, cell: &str| format!("{name:<34} {cell:>14}");
    assert_eq!(report(&["STEP", "VERDICT"], &wide), [line("STEP", "VERDICT"), line(long, "a wide verdict"), line("b", "PASS")]);
    // A short name's column is 28 wide and a short cell's 10, the columns one space apart.
    let short = rows(&[["eevdf", "1.5", "22"], ["a", "", ""]]);
    assert_eq!(report(&["SCHEDULER", "MEAN", "N"], &short), [format!("{:<28} {:>10} {:>10}", "SCHEDULER", "MEAN", "N"), format!("{:<28} {:>10} {:>10}", "eevdf", "1.5", "22"), "a".to_string()]);
    // A header as long as the names widens their column as a name does.
    let header = ["a-header-longer-than-any-of-the-names", "N"];
    assert_eq!(report(&header, &rows(&[["a", "1"]])), [format!("{:<38} {:>10}", header[0], "N"), format!("{:<38} {:>10}", "a", "1")]);
}

#[test]
fn a_table_sets_each_column_as_it_is_told() {
    let columns = [right(0, 0), left(2, 0), right(2, 12)];
    let said = laid(&columns, &["CORES", "ARM", "AT MOST"], &rows(&[["12", "old", "no bound"], ["ALL", "", "1 h 2 min"]]));
    assert_eq!(said, ["CORES  ARM       AT MOST", "   12  old      no bound", "  ALL          1 h 2 min"]);
    // A cell wider than its column's least widens the column, and a column
    // is as wide as its cells are long in characters.
    let wider = laid(&[right(4, 2), left(1, 0)], &["N", "NAME"], &rows(&[["12345", "é"], ["1", "ab"]]));
    assert_eq!(wider, ["        N NAME", "    12345 é", "        1 ab"]);
    // A table with no header is its rows, and a cell past the last column is left out.
    assert_eq!(laid(&[left(6, 0), left(2, 0)], &[""; 0], &rows(&[["old", "1.5", "x"], ["newer", "0.25", "y"]])), ["      old    1.5", "      newer  0.25"]);
    assert_eq!(laid(&[left(0, 0)], &["A"], &rows::<1>(&[])), ["A"]);
}
