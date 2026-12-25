//! US-L1-15 in the window, by keyboard: cells are edited in place, rows and columns come and go
//! from the table's menu, and the table is heard as a table.
use egui::accesskit::Role;
use egui::{Key, Modifiers};
use egui_kittest::kittest::{NodeT, Queryable};

use crate::editor::Page;
use crate::shell::press;

/// Ctrl: the test window says it runs on Linux on every machine.
const MOD: Modifiers = Modifiers::COMMAND;

const TABLE: &str = "| Shot | Lens |\n| --- | --- |\n| one |  |\n";

/// The cells in reading order: (name, value, focused).
fn cells(p: &Page) -> Vec<(String, String, bool)> {
    let mut out: Vec<(egui::Pos2, (String, String, bool))> = [Role::ColumnHeader, Role::Cell]
        .into_iter()
        .flat_map(|role| p.h.query_all_by_role(role).collect::<Vec<_>>())
        .map(|n| {
            let a = n.accesskit_node();
            (n.rect().min, (a.label().unwrap_or_default(), a.value().unwrap_or_default(), n.is_focused()))
        })
        .collect();
    out.sort_by(|a, b| a.0.y.total_cmp(&b.0.y).then(a.0.x.total_cmp(&b.0.x)));
    out.into_iter().map(|c| c.1).collect()
}

fn values(p: &Page) -> Vec<String> {
    cells(p).into_iter().map(|c| c.1).collect()
}

/// The place, in reading order, of the cell with the focus.
fn focused(p: &Page) -> Option<usize> {
    cells(p).iter().position(|c| c.2)
}

fn typed(p: &mut Page, text: &str) {
    for c in text.chars() {
        p.type_text(&c.to_string());
    }
}

fn click_cell(p: &mut Page, n: usize) {
    let mut rects: Vec<egui::Rect> =
        [Role::ColumnHeader, Role::Cell].into_iter().flat_map(|role| p.h.query_all_by_role(role).map(|n| n.rect()).collect::<Vec<_>>()).collect();
    rects.sort_by(|a, b| a.min.y.total_cmp(&b.min.y).then(a.min.x.total_cmp(&b.min.x)));
    p.click_at(rects[n].center());
}

#[test]
fn at_l1_15_a_cells_are_typed_in_and_tab_at_the_last_one_adds_a_row() {
    let mut p = Page::new("tab", TABLE);
    click_cell(&mut p, 2);
    assert_eq!(focused(&p), Some(2));
    press(&mut p.h, MOD, Key::End);
    typed(&mut p, " two");
    p.key(Key::Tab);
    assert_eq!(focused(&p), Some(3));
    typed(&mut p, "35mm");
    p.key(Key::Tab);
    assert_eq!(p.body(), "| Shot | Lens |\n| --- | --- |\n| one two | 35mm |\n|  |  |\n");
    assert_eq!(focused(&p), Some(4), "{:?}", cells(&p));
    typed(&mut p, "three");
    press(&mut p.h, Modifiers::SHIFT, Key::Tab);
    assert_eq!(focused(&p), Some(3));
    assert!(p.body().ends_with("| three |  |\n"), "{:?}", p.body());
}

#[test]
fn arrows_and_enter_move_between_cells_and_escape_and_f6_leave() {
    let mut p = Page::new("arrows", "above\n\n| a | b |\n| --- | --- |\n| c | d |\n");
    p.click(0);
    press(&mut p.h, MOD, Key::End);
    p.key(Key::ArrowDown);
    assert_eq!(focused(&p), Some(0), "into the table: {:?}", cells(&p));
    p.key(Key::ArrowDown);
    assert_eq!(focused(&p), Some(2));
    p.key(Key::ArrowRight);
    p.key(Key::ArrowRight);
    assert_eq!(focused(&p), Some(3));
    p.key(Key::ArrowUp);
    assert_eq!(focused(&p), Some(1));
    p.key(Key::Enter);
    assert_eq!(focused(&p), Some(3));
    // Below the last row is a line to write on.
    p.key(Key::Enter);
    typed(&mut p, "after");
    assert!(p.body().ends_with("| c | d |\n\nafter\n"), "{:?}", p.body());
    for key in [Key::Escape, Key::F6] {
        click_cell(&mut p, 0);
        p.key(key);
        assert_eq!(focused(&p), None, "{key:?}");
    }
    // Shift+Tab goes back through the cells and out of the table: no trap.
    click_cell(&mut p, 1);
    press(&mut p.h, Modifiers::SHIFT, Key::Tab);
    press(&mut p.h, Modifiers::SHIFT, Key::Tab);
    assert_eq!(focused(&p), None);
    typed(&mut p, "!");
    assert!(p.body().starts_with("above!\n"), "{:?}", p.body());
}

#[test]
fn cells_have_marks_and_are_heard_with_their_column_and_row() {
    let mut p = Page::new("heard", TABLE);
    assert!(p.h.query_by_role(Role::Table).is_some());
    assert_eq!(p.h.query_all_by_role(Role::Row).count(), 2);
    let names: Vec<String> = cells(&p).into_iter().map(|c| c.0).collect();
    assert!(names[2].starts_with("one") && names[2].contains("Shot") && names[2].contains("row 2"), "{names:?}");
    assert!(names[3].contains("Lens"), "{names:?}");
    click_cell(&mut p, 2);
    press(&mut p.h, MOD, Key::A);
    press(&mut p.h, MOD, Key::B);
    assert!(p.body().contains("| **one** |"), "{:?}", p.body());
    assert_eq!(values(&p)[2], "one", "the signs are not shown");
}

#[test]
fn at_l1_15_b_the_table_menu_inserts_and_deletes_rows_and_columns_by_keyboard() {
    let mut p = Page::new("menu", TABLE);
    click_cell(&mut p, 0);
    for (action, body) in [
        ("Insert row below", "| Shot | Lens |\n| --- | --- |\n|  |  |\n| one |  |\n"),
        ("Insert column to the right", "| Shot |  | Lens |\n| --- | --- | --- |\n| one |  |  |\n"),
        ("Delete row", "| one |  |\n| --- | --- |\n"),
        ("Delete column", "| Lens |\n| --- |\n|  |\n"),
        ("Delete table", ""),
    ] {
        press(&mut p.h, MOD | Modifiers::SHIFT, Key::Enter);
        assert!(p.h.query_by_label(action).is_some(), "{action}");
        for _ in 0..5 {
            if p.h.query_all_by_label(action).any(|n| n.is_focused()) {
                break;
            }
            p.key(Key::Tab);
        }
        p.key(Key::Enter);
        assert_eq!(p.body(), body, "{action}");
        assert_eq!(focused(&p).is_some(), !body.is_empty(), "the focus is back in a cell after {action}");
        p.undo();
        assert_eq!(p.body(), TABLE, "{action}: one undo step");
    }
}

#[test]
fn at_l1_15_c_a_full_table_says_to_use_a_database() {
    let body = format!("| h |\n| --- |\n{}", "| x |\n".repeat(99));
    let mut p = Page::new("full", &body);
    click_cell(&mut p, 1);
    press(&mut p.h, MOD | Modifiers::SHIFT, Key::Enter);
    p.key(Key::Enter);
    assert_eq!(p.body(), body);
    assert!(p.h.state().status().contains("database"), "{}", p.h.state().status());
}

#[test]
fn a_wide_table_scrolls_in_itself_and_the_caret_stays_in_sight() {
    let row = |cell: &str| format!("|{}\n", format!(" {cell} |").repeat(20));
    let body = format!("{}{}{}", row("a heading of some length"), row("---"), row("v"));
    let mut p = Page::new("wide", &body);
    click_cell(&mut p, 20);
    for _ in 0..19 {
        p.key(Key::Tab);
    }
    p.h.run();
    let last = p.h.query_all_by_role(Role::Cell).find(|n| n.is_focused()).expect("a focused cell").rect();
    assert!(last.min.x >= 0.0 && last.max.x <= 1000.0, "{last:?}");
}

#[test]
fn slash_table_makes_a_table_in_an_empty_block_or_after_it_and_one_undo_takes_it_back() {
    let table = "|  |  |\n| --- | --- |\n|  |  |\n";
    for (tag, start, expected) in [("slash-empty", "&nbsp;\n", table.to_owned()), ("slash-after", "word\n", format!("word \n\n{table}"))] {
        let mut p = Page::new(tag, start);
        p.click(0);
        press(&mut p.h, MOD, Key::End);
        if start == "word\n" {
            p.type_text(" ");
        }
        typed(&mut p, "/table");
        p.key(Key::Enter);
        assert_eq!(p.body(), expected);
        assert_eq!(focused(&p), Some(0), "the caret is in the first cell: {:?}", cells(&p));
        typed(&mut p, "h");
        assert!(p.body().contains("| h |  |"), "{:?}", p.body());
        p.undo();
        p.undo();
        assert!(p.body().contains("/table"), "{:?}", p.body());
    }
}

#[test]
fn every_cell_the_focused_one_too_is_in_a_row_of_its_table() {
    let mut p = Page::new("tree", TABLE);
    click_cell(&mut p, 2);
    assert_eq!(focused(&p), Some(2));
    for role in [Role::ColumnHeader, Role::Cell] {
        for cell in p.h.query_all_by_role(role) {
            let row = cell.accesskit_node().parent().expect("a parent");
            assert_eq!(row.role(), Role::Row);
            assert_eq!(row.parent().map(|t| t.role()), Some(Role::Table));
        }
    }
}

#[test]
fn a_cell_shows_no_sign_and_what_is_typed_in_it_is_what_is_shown() {
    let mut p = Page::new("cell-signs", "| **S** | [L](https://example.org) |\n| --- | --- |\n| a **b** | `c` |\n");
    assert_eq!(values(&p), ["S", "L", "a b", "c"]);
    let names: Vec<String> = cells(&p).into_iter().map(|c| c.0).collect();
    assert!(names[2].contains("column S,"), "{names:?}");
    click_cell(&mut p, 2);
    press(&mut p.h, MOD, Key::Home);
    p.key(Key::ArrowRight);
    p.key(Key::ArrowRight);
    p.key(Key::ArrowRight);
    p.key(Key::Backspace);
    assert_eq!(values(&p)[2], "a ");
    assert!(!p.body().contains("a **"), "{}", p.body());
    // Closed signs apply; a pipe, a dash and a lone star are what they look like.
    for text in ["- 1 | 2 * 3 * 4", "# x", "a\\b", "**w**"] {
        press(&mut p.h, MOD, Key::A);
        p.key(Key::Backspace);
        typed(&mut p, text);
        assert_eq!(values(&p)[2], text.trim_matches('*'), "{:?}", p.body());
        assert_eq!(values(&p).len(), 4, "the table stays one: {:?}", p.body());
    }
    assert!(p.body().ends_with("| **w** | `c` |\n"), "{:?}", p.body());
    p.undo();
    assert_eq!(values(&p)[2], "**w**", "one undo gives the typed signs back");
}

#[test]
fn a_table_moves_by_keyboard_and_has_a_handle_and_the_marks_in_its_menu() {
    let mut p = Page::new("table-move", &format!("above\n\n{TABLE}"));
    click_cell(&mut p, 2);
    assert!(p.h.query_by_label("Move block: Table").is_some());
    press(&mut p.h, MOD | Modifiers::SHIFT, Key::ArrowUp);
    assert_eq!(p.body(), format!("{TABLE}\nabove\n"));
    assert_eq!(focused(&p), Some(2), "the caret stays in its cell");
    press(&mut p.h, MOD, Key::A);
    press(&mut p.h, MOD | Modifiers::SHIFT, Key::Enter);
    p.h.get_by_label("Bold").click();
    p.h.run();
    assert!(p.body().contains("| **one** |"), "{}", p.body());
}

#[test]
fn a_large_table_draws_the_cells_in_sight_and_the_keys_reach_the_others() {
    let mut body = format!("|{}\n|{}\n", " h |".repeat(10), " --- |".repeat(10));
    for r in 1..90 {
        body.push_str(&format!("| r{r} |{}\n", " x |".repeat(9)));
    }
    let mut p = Page::new("table-large", &body);
    let drawn = cells(&p).len();
    assert!(drawn > 50 && drawn < 900, "{drawn}");
    click_cell(&mut p, 0);
    for _ in 1..90 {
        p.key(Key::ArrowDown);
    }
    let at = cells(&p).into_iter().find(|c| c.2).expect("a focused cell");
    assert_eq!(at.1, "r89");
}
