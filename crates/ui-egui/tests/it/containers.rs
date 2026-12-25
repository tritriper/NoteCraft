//! US-L1-05 in the window, by keyboard: quotes, callouts, code, dividers and toggles.
use egui::accesskit::Role;
use egui::{Key, Modifiers};
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

use crate::editor::Page;
use crate::shell::press;

/// Ctrl: the test window says it runs on Linux on every machine.
const MOD: Modifiers = Modifiers::COMMAND;

/// What assistive technology hears of a block.
#[derive(Debug)]
struct Seen {
    role: Role,
    name: String,
    value: String,
    about: String,
    focused: bool,
    left: f32,
    top: f32,
}

fn seen(p: &Page) -> Vec<Seen> {
    let roles = [Role::Paragraph, Role::Heading, Role::Code, Role::Blockquote, Role::Note, Role::ListItem, Role::Splitter];
    let mut out: Vec<Seen> = roles
        .into_iter()
        .flat_map(|role| p.h.query_all_by_role(role).collect::<Vec<_>>())
        .map(|n| {
            let a = n.accesskit_node();
            Seen {
                role: a.role(),
                name: a.label().unwrap_or_default(),
                value: a.value().unwrap_or_default(),
                about: a.description().unwrap_or_default(),
                focused: n.is_focused(),
                left: n.rect().min.x,
                top: n.rect().min.y,
            }
        })
        .collect();
    out.sort_by(|a, b| a.top.total_cmp(&b.top));
    out
}

fn values(p: &Page) -> Vec<String> {
    seen(p).into_iter().map(|b| b.value).collect()
}

/// Into the text from the first block and down `rows` lines.
fn walk(p: &mut Page, rows: usize) {
    p.click(0);
    press(&mut p.h, MOD, Key::Home);
    for _ in 0..rows {
        p.key(Key::ArrowDown);
    }
}

fn focused(p: &Page) -> String {
    seen(p).into_iter().find(|b| b.focused).map(|b| b.value).unwrap_or_default()
}

fn typed(p: &mut Page, text: &str) {
    for c in text.chars() {
        p.type_text(&c.to_string());
    }
}

#[test]
fn at_l1_05_a_every_block_is_drawn_with_its_role_name_and_children() {
    let body = "> q\n>\n> in quote\n\n> [!WARNING]\n> 🔥 careful\n\n```rust\nfn a() {}\n```\n\n---\n\n<details>\n<summary>more</summary>\n\nhidden\n\n</details>\n";
    let mut p = Page::new("all", body);
    let b = seen(&p);
    let roles: Vec<Role> = b.iter().map(|b| b.role).collect();
    assert_eq!(roles, [Role::Blockquote, Role::Paragraph, Role::Note, Role::Code, Role::Splitter, Role::Paragraph, Role::Paragraph], "{b:?}");
    assert!(b[1].left > b[0].left, "a child is further in: {b:?}");
    assert!(b[6].left > b[5].left, "{b:?}");
    assert!(b[2].name.starts_with("Warning"), "{}", b[2].name);
    assert!(b[3].name.starts_with("Language: Rust"), "{}", b[3].name);
    assert_eq!(b[3].value, "fn a() {}");
    assert!(b[5].about.contains("Toggle, open"), "{}", b[5].about);
    p.reopen();
    assert_eq!(seen(&p).len(), 7);
    assert_eq!(p.body(), body);
}

#[test]
fn at_l1_05_b_the_language_is_picked_by_keyboard() {
    let mut p = Page::new("lang", "intro\n\n```\nx\n```\n");
    walk(&mut p, 1);
    assert_eq!(focused(&p), "x");
    press(&mut p.h, MOD | Modifiers::SHIFT, Key::Enter);
    assert!(p.h.query_all_by_role(Role::Button).any(|b| b.accesskit_node().label().as_deref() == Some("Plain text") && b.is_focused()));
    // Tab goes through the languages, Enter takes one.
    p.key(Key::Tab);
    p.key(Key::Enter);
    assert_eq!(p.body(), "intro\n\n```rust\nx\n```\n");
    assert_eq!(focused(&p), "x", "the focus is back in the code");
    // Escape closes the menu and changes nothing.
    press(&mut p.h, MOD | Modifiers::SHIFT, Key::Enter);
    p.key(Key::Escape);
    assert!(p.h.query_by_label("Python").is_none());
    assert_eq!(focused(&p), "x");
    assert_eq!(p.body(), "intro\n\n```rust\nx\n```\n");
}

/// The galley the drawn text `code` is painted with.
fn painted(p: &Page, code: &str) -> std::sync::Arc<egui::Galley> {
    fn find<'a>(shape: &'a egui::Shape, code: &str) -> Option<&'a egui::epaint::TextShape> {
        match shape {
            egui::Shape::Text(t) if t.galley.job.text == code => Some(t),
            egui::Shape::Vec(all) => all.iter().find_map(|s| find(s, code)),
            _ => None,
        }
    }
    p.h.output().shapes.iter().find_map(|s| find(&s.shape, code)).expect("the code is drawn").galley.clone()
}

/// The colour each character is painted in, transparent for one that paints nothing.
fn colours(galley: &egui::Galley) -> Vec<egui::Color32> {
    let mut out = Vec::new();
    for row in &galley.rows {
        for glyph in &row.glyphs {
            let drawn = row.visuals.mesh.vertices.get(glyph.first_vertex as usize).filter(|_| !glyph.uv_rect.is_nothing());
            out.push(drawn.map_or(egui::Color32::TRANSPARENT, |v| v.color));
        }
        out.extend(row.ends_with_newline.then_some(egui::Color32::TRANSPARENT));
    }
    out
}

/// Where every row, glyph and caret place of a galley is.
fn geometry(galley: &egui::Galley) -> String {
    let rows: Vec<_> =
        galley.rows.iter().map(|r| (r.pos, r.row.size, r.row.glyphs.iter().map(|g| (g.chr, g.pos, g.advance_width)).collect::<Vec<_>>())).collect();
    let carets: Vec<_> = (0..=galley.job.text.chars().count()).map(|i| galley.pos_from_cursor(egui::text::CCursor::new(i))).collect();
    format!("{:?} {rows:?} {carets:?}", galley.size())
}

#[test]
fn at_l1_05_b_once_rust_is_picked_its_keywords_are_drawn_in_another_colour_than_its_names() {
    // A line long enough to wrap.
    let code = format!("let a = \"b\"; // c\nfn f() {{ {} }}", "let x = 1; ".repeat(20));
    let mut p = Page::new("colours", &format!("intro\n\n```\n{code}\n```\n"));
    let plain = painted(&p, &code);
    let inks: Vec<_> = colours(&plain).into_iter().filter(|c| *c != egui::Color32::TRANSPARENT).collect();
    assert!(inks.iter().all(|c| *c == inks[0]), "plain text has one colour");
    assert!(plain.rows.len() > 2, "the long line wraps");
    walk(&mut p, 1);
    press(&mut p.h, MOD | Modifiers::SHIFT, Key::Enter);
    p.key(Key::Tab);
    p.key(Key::Enter);
    assert_eq!(p.body(), format!("intro\n\n```rust\n{code}\n```\n"));
    let coloured = painted(&p, &code);
    let drawn = colours(&coloured);
    let (keyword, name, string, comment) = (drawn[0], drawn[4], drawn[8], drawn[13]);
    assert_eq!(name, colours(&plain)[0], "a name keeps the colour of text");
    assert!(keyword != name && string != name && comment != name && keyword != string, "{drawn:?}");
    assert_eq!(geometry(&coloured), geometry(&plain), "only the colour changes");
    p.h.step();
    assert!(std::sync::Arc::ptr_eq(&coloured, &painted(&p, &code)), "nothing is built again");
}

#[test]
fn an_unknown_language_is_kept_and_its_code_shown_as_plain_text() {
    let p = Page::new("unknown", "```klingon\n**x** [y](z)\n```\n");
    let b = seen(&p);
    assert!(b[0].name.starts_with("Language: klingon"), "{b:?}");
    assert_eq!(b[0].value, "**x** [y](z)");
}

#[test]
fn at_l1_05_c_the_callout_kind_and_emoji_are_changed_by_keyboard() {
    let mut p = Page::new("callout", "intro\n\n> [!NOTE]\n> a\n");
    walk(&mut p, 1);
    p.key(Key::End);
    press(&mut p.h, MOD | Modifiers::SHIFT, Key::Enter);
    p.key(Key::Tab);
    p.key(Key::Enter);
    assert_eq!(p.body(), "intro\n\n> [!TIP]\n> a\n");
    press(&mut p.h, MOD | Modifiers::SHIFT, Key::Enter);
    // Past the kinds to the emoji field: Tip has the focus, four Tabs reach the field.
    for _ in 0..4 {
        p.key(Key::Tab);
    }
    p.type_text("🎬");
    p.key(Key::Enter);
    assert_eq!(p.body(), "intro\n\n> [!TIP]\n> 🎬 a\n");
    assert_eq!(focused(&p), "🎬 a");
    p.type_text("!");
    assert_eq!(focused(&p), "🎬 a!", "the caret stayed at the end of the text");
}

#[test]
fn at_l1_05_d_a_toggle_closes_and_opens_without_changing_the_file() {
    let body = "<details>\n<summary>more</summary>\n\nhidden\n\n</details>\n\nafter\n";
    let mut p = Page::new("toggle", body);
    walk(&mut p, 0);
    press(&mut p.h, MOD, Key::Enter);
    assert_eq!(values(&p), ["more", "after"]);
    assert!(seen(&p)[0].about.contains("Toggle, closed"), "{}", seen(&p)[0].about);
    assert_eq!(p.body(), body);
    // The arrows step over what is hidden.
    p.key(Key::ArrowDown);
    assert_eq!(focused(&p), "after");
    p.key(Key::ArrowUp);
    assert_eq!(focused(&p), "more");
    press(&mut p.h, MOD, Key::Enter);
    assert_eq!(values(&p), ["more", "hidden", "after"]);
    assert_eq!(p.body(), body);
    // Closed from the control channel with the caret inside: the caret goes to the title.
    p.key(Key::ArrowDown);
    assert_eq!(focused(&p), "hidden");
    let page = p.id().to_owned();
    let id = p.h.state_mut().run_command("page.get", &json!({ "page": page, "format": "blocks" })).unwrap()["blocks"][0]["block"].clone();
    let done = p.h.state_mut().run_command("ui.toggleBlock", &json!({ "block": id })).unwrap();
    assert_eq!(done["open"], false);
    p.h.run();
    assert_eq!((values(&p).len(), focused(&p)), (2, "more".to_string()));
    // Undo of a change inside opens the toggle again.
    press(&mut p.h, MOD, Key::Enter);
    p.key(Key::ArrowDown);
    p.type_text("!");
    p.key(Key::ArrowUp);
    press(&mut p.h, MOD, Key::Enter);
    p.undo();
    assert_eq!(values(&p), ["more", "hidden", "after"]);
}

#[test]
fn at_l1_05_e_tab_nests_a_paragraph_under_a_quote_and_shift_tab_takes_it_out() {
    let mut p = Page::new("nest", "> q\n\nchild\n");
    walk(&mut p, 1);
    p.key(Key::Tab);
    assert_eq!(p.body(), "> q\n>\n> child\n");
    assert_eq!(focused(&p), "child");
    press(&mut p.h, Modifiers::SHIFT, Key::Tab);
    assert_eq!(p.body(), "> q\n\nchild\n");
    assert_eq!(focused(&p), "child");
    p.reopen();
}

#[test]
fn marks_typed_at_the_start_make_blocks() {
    let mut p = Page::new("marks", "start\n");
    p.click(0);
    p.key(Key::End);
    p.key(Key::Enter);
    typed(&mut p, "> said");
    assert_eq!(p.body(), "start\n\n> said\n");
    p.key(Key::Enter);
    typed(&mut p, "```rust");
    p.key(Key::Enter);
    typed(&mut p, "let a;");
    p.key(Key::Enter);
    typed(&mut p, "@x");
    assert_eq!(p.body(), "start\n\n> said\n\n```rust\nlet a;\n@x\n```\n");
    press(&mut p.h, MOD, Key::Enter);
    typed(&mut p, "---");
    p.key(Key::Enter);
    typed(&mut p, "end");
    assert_eq!(p.body(), "start\n\n> said\n\n```rust\nlet a;\n@x\n```\n\n---\n\nend\n");
}

#[test]
fn tab_indents_code_shift_tab_takes_a_level_away_and_there_is_always_a_way_out() {
    let mut p = Page::new("code", "```\nx\n```\n");
    walk(&mut p, 0);
    p.key(Key::Tab);
    assert_eq!(p.body(), "```\n    x\n```\n");
    assert_eq!(focused(&p), "    x", "Tab stays in the code");
    press(&mut p.h, Modifiers::SHIFT, Key::Tab);
    assert_eq!(p.body(), "```\nx\n```\n");
    assert_eq!(focused(&p), "x", "and so does Shift+Tab");
    for leave in [Modifiers::NONE, Modifiers::SHIFT] {
        walk(&mut p, 0);
        p.key(Key::Escape);
        press(&mut p.h, leave, Key::Tab);
        assert!(seen(&p).iter().all(|b| !b.focused), "Escape then {leave:?}+Tab leaves");
    }
    walk(&mut p, 0);
    p.key(Key::F6);
    assert!(seen(&p).iter().all(|b| !b.focused), "F6 leaves");
}

#[test]
fn the_block_menu_opens_with_each_of_its_keys() {
    let mut p = Page::new("menukeys", "```\nx\n```\n");
    for (mods, key) in [(MOD | Modifiers::SHIFT, Key::Enter), (Modifiers::SHIFT, Key::F10), (Modifiers::NONE, Key::Menu)] {
        walk(&mut p, 0);
        press(&mut p.h, mods, key);
        assert!(p.h.query_by_label("Plain text").is_some(), "{mods:?} {key:?}");
        p.key(Key::Escape);
        assert!(p.h.query_by_label("Plain text").is_none(), "{mods:?} {key:?}");
    }
}

#[test]
fn at_l1_05_f_enter_in_an_empty_last_line_leaves_a_quote() {
    let mut p = Page::new("leave", "> q\n>\n> a\n");
    walk(&mut p, 1);
    p.key(Key::End);
    p.key(Key::Enter);
    p.key(Key::Enter);
    typed(&mut p, "out");
    assert_eq!(p.body(), "> q\n>\n> a\n\nout\n");
}

#[test]
fn a_divider_is_taken_away_from_the_line_around_it() {
    let mut p = Page::new("rule", "a\n\n---\n");
    walk(&mut p, 0);
    p.key(Key::ArrowDown);
    p.key(Key::Backspace);
    assert_eq!(p.body(), "a\n");
    let mut p = Page::new("rule2", "a\n\n---\n\nb\n");
    walk(&mut p, 2);
    assert_eq!(focused(&p), "b", "the arrows stop on the divider, then on the text");
    press(&mut p.h, MOD, Key::Home);
    p.key(Key::Backspace);
    assert_eq!(p.body(), "a\n\nb\n");
}

#[test]
fn deleting_into_a_closed_toggle_opens_it_first() {
    let body = "<details>\n<summary>more</summary>\n\nhidden\n\n</details>\n\nafter\n";
    // Delete at the end of the title, Backspace at the start of the line after.
    for (rows, edge, key) in [(0, Key::End, Key::Delete), (1, Key::Home, Key::Backspace)] {
        let mut p = Page::new("shut", body);
        walk(&mut p, 0);
        press(&mut p.h, MOD, Key::Enter);
        if rows > 0 {
            p.key(Key::ArrowDown);
        }
        p.key(edge);
        p.key(key);
        assert_eq!(p.body(), body, "{key:?}: nothing is changed unseen");
        assert_eq!(values(&p), ["more", "hidden", "after"], "{key:?}: and what would be joined is shown");
        assert!(p.h.state().status().contains("opened"), "{:?}", p.h.state().status());
    }
}

#[test]
fn what_looks_like_a_link_in_code_is_not_one() {
    let mut p = Page::new("codelink", "```\n[a](b.md)\n```\n");
    walk(&mut p, 0);
    p.key(Key::ArrowRight);
    p.key(Key::ArrowRight);
    press(&mut p.h, Modifiers::ALT, Key::Enter);
    assert!(p.h.query_by_label("Remove link").is_none());
    assert!(p.h.state().status().contains("no link"), "{:?}", p.h.state().status());
}

#[test]
fn the_lines_of_a_long_code_block_have_their_colours_once_in_sight() {
    let code: String = (0..300).map(|i| format!("let a{i} = \"é{i}\"; // c\n")).collect();
    let mut p = Page::new("long-code", &format!("```rust\n{code}```\n"));
    let line = |p: &Page, n: usize| {
        let galley = painted(p, code.trim_end());
        let from: usize = code.lines().take(n).map(|l| l.chars().count() + 1).sum();
        let drawn = colours(&galley);
        (drawn[from], drawn[from + 4])
    };
    let (keyword, name) = line(&p, 0);
    assert_ne!(keyword, name);
    assert_eq!(line(&p, 2), (keyword, name));
    assert_eq!(line(&p, 298), (name, name), "out of sight, nothing is coloured yet");
    let top = p.h.get_by_role(Role::Code).rect().left_top();
    p.click_at(top + egui::vec2(40.0, 60.0));
    press(&mut p.h, MOD, Key::End);
    assert_eq!(line(&p, 298), (keyword, name));
}
