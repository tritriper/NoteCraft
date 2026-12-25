//! Simple tables (US-L1-15, file-format §4.5): what is read, what keeps its bytes, what stays
//! source.

use notecraft_md::links::{retitle_links, rewrite_link_destinations};
use notecraft_md::{Align, Document, Table, read_table, write_table};

fn read(src: &str) -> Table {
    read_table(src).unwrap_or_else(|| panic!("no table in {src:?}"))
}

fn texts(t: &Table) -> Vec<Vec<String>> {
    (0..t.rows()).map(|r| (0..t.columns()).map(|c| t.cell(r, c).unwrap_or_default()).collect()).collect()
}

fn owned(rows: &[&[&str]]) -> Vec<Vec<String>> {
    rows.iter().map(|r| r.iter().map(ToString::to_string).collect()).collect()
}

#[test]
fn cells_and_alignment_are_read_and_an_unchanged_table_keeps_its_bytes() {
    for src in [
        "| a | b | c |\n|:--|:-:|--:|\n| 1 | 2 | 3 |",
        "a|b|c\n:--|:-:|--:\n1|2|3",
        "  |   a   | b|c |  \n  | :-- | :-: | --: |\n  |1|2 | 3|",
        "| a | b | c |\r\n|:--|:-:|--:|\r\n| 1 | 2 | 3 |",
    ] {
        let t = read(src);
        assert_eq!(texts(&t), owned(&[&["a", "b", "c"], &["1", "2", "3"]]), "{src:?}");
        assert_eq!([t.align(0), t.align(1), t.align(2)], [Align::Left, Align::Center, Align::Right], "{src:?}");
        assert_eq!(write_table(&t).as_deref(), Ok(src));
    }
}

#[test]
fn pipes_short_and_long_rows_and_one_column_are_read_as_a_viewer_shows_them() {
    let t = read("| a | b |\n| - | - |\n| x \\| y | `p\\|q` |\n| short |\n| 1 | 2 | extra |");
    assert_eq!(texts(&t), owned(&[&["a", "b"], &["x | y", "`p|q`"], &["short", ""], &["1", "2"]]));
    assert_eq!(texts(&read("|a|\n|-|\nb")), owned(&[&["a"], &["b"]]));
    // What a viewer would not read as a table is none.
    for src in ["a | b\n---\n", "| a |\n| b |", "text", "| a | b |\n|---|"] {
        assert!(read_table(src).is_none(), "{src:?}");
    }
}

#[test]
fn a_change_writes_only_the_rows_it_concerns() {
    let src = "|  a  |b|\n|:----|-:|\n|   c |  d  |\n| e | f | extra |\n| g |";
    let mut t = read(src);
    t.set_cell(1, 1, "a|b\\");
    assert_eq!(write_table(&t).unwrap(), "|  a  |b|\n|:----|-:|\n|   c |  a\\|b\\  |\n| e | f | extra |\n| g |");
    assert_eq!(read(&write_table(&t).unwrap()).cell(1, 1).as_deref(), Some("a|b\\"));

    let mut t = read(src);
    t.insert_row(2);
    let out = write_table(&t).unwrap();
    let kept: Vec<&str> = out.lines().filter(|l| src.lines().any(|s| s == *l)).collect();
    assert_eq!((out.lines().count(), kept), (6, src.lines().collect()), "{out}");

    let mut t = read(src);
    t.insert_column(1);
    let after = read(&write_table(&t).unwrap());
    assert_eq!(texts(&after), owned(&[&["a", "", "b"], &["c", "", "d"], &["e", "", "f"], &["g", "", ""]]));
    assert_eq!([after.align(0), after.align(1), after.align(2)], [Align::Left, Align::None, Align::Right]);
    // What a viewer does not show stays in the file.
    assert!(write_table(&t).unwrap().contains("extra"));
    t.delete_column(1);
    assert_eq!(write_table(&t).unwrap(), src);
    assert!(t.delete_row(2).is_ok());
    assert_eq!(texts(&t), owned(&[&["a", "b"], &["c", "d"], &["g", ""]]));
}

#[test]
fn spaces_at_the_ends_of_a_cell_and_text_like_their_written_form_read_back() {
    let t = read("| h |\n|---|\n| x |");
    for text in [" ", "a ", " a", "  a  ", "\ta\t", "&#32;", "a&#32;", "\\&#32;", "a\\&#9;", "&#32;&#32;", "", "|", "\\|", "a\\", "# x", "- y", "> z"]
    {
        let mut n = t.clone();
        n.set_cell(1, 0, text);
        let out = write_table(&n).unwrap_or_else(|e| panic!("{text:?}: {e:?}"));
        assert_eq!(read(&out).cell(1, 0).as_deref(), Some(text), "{out:?}");
    }
}

#[test]
fn rows_without_outer_pipes_stay_a_table_when_cells_empty_or_columns_go() {
    let src = "a|b\n-|-\nc|d";
    for (row, column, text) in [(1, 0, ""), (1, 1, ""), (0, 0, ""), (1, 0, "# x"), (1, 0, "- x")] {
        let mut t = read(src);
        t.set_cell(row, column, text);
        let out = write_table(&t).unwrap();
        assert_eq!(read(&out).cell(row, column).as_deref(), Some(text), "{out:?}");
        assert_eq!((read(&out).rows(), read(&out).columns()), (2, 2), "{out:?}");
    }
    for column in [0, 1] {
        let mut t = read(src);
        t.delete_column(column);
        let after = read(&write_table(&t).unwrap());
        assert_eq!((after.rows(), after.columns()), (2, 1));
    }
}

#[test]
fn a_table_is_found_in_a_list_item_and_hostile_tables_are_read_in_linear_time() {
    let doc = Document::parse("- item\n\n  | a |\n  |---|\n  | b |\n- next\n");
    let items = doc.list_items(0).expect("the list keeps its model");
    assert_eq!(items.len(), 3, "{items:?}");
    assert!(read_table(&items[1].text).is_some());

    let pipes = "|".repeat(100_000);
    let long = format!("|a|b|\n|-|-|\n{pipes}");
    let t = read(&long);
    assert_eq!(write_table(&t).as_deref(), Ok(long.as_str()));
    // More cells than the model holds: kept as source.
    for src in [format!("{pipes}\n{}|\n", "|-".repeat(100_000)), format!("{}|\n{}|\n{}", "|a".repeat(300), "|-".repeat(300), "|x|\n".repeat(300))] {
        assert!(read_table(src.trim_end()).is_none());
    }
}

#[test]
fn a_new_path_and_new_words_in_a_cell_stay_one_cell() {
    let src = "| a | b |\n|---|---|\n| [B](b.md) | x |\n\n[B](b.md)\n";
    let moved = rewrite_link_destinations(src, 100, &mut |d| (d == "b.md").then(|| "a|b.md".to_string())).unwrap().unwrap();
    assert!(moved.contains("| [B](a\\|b.md) | x |") && moved.ends_with("[B](a|b.md)\n"), "{moved}");
    // And it is found and rewritten again.
    let back = rewrite_link_destinations(&moved, 100, &mut |d| (d == "a|b.md").then(|| "b.md".to_string())).unwrap().unwrap();
    assert_eq!(back, src);
    let named = retitle_links(src, 100, "p | q", &mut |_| true).unwrap().text.unwrap();
    let table = read(named.split("\n\n").next().unwrap());
    assert_eq!((table.columns(), table.cell(1, 0).as_deref()), (2, Some("[p | q](b.md)")));
}
