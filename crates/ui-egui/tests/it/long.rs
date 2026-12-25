//! SPEC §5.1.4 (ENF-04): a long page is drawn only where it is in sight, and nothing else changes.

use egui::{Event, Key, Modifiers, vec2};
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::editor::{Page, blocks};
use crate::shell::press;

/// `n` blocks of different heights, block `i` starting with `p{i}`.
fn long_page(n: usize) -> String {
    let one = |i: usize| match i % 5 {
        0 => format!("## p{i}\n\n"),
        1 => format!("p{i} {}\n\n", "word ".repeat(60).trim_end()),
        2 => format!("```\np{i}\nx\n```\n\n"),
        _ => format!("p{i} **b**\n\n"),
    };
    (0..n).map(one).collect()
}

fn scroll(p: &mut Page, by: f32) {
    p.h.hover_at(egui::pos2(700.0, 300.0));
    p.h.event(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, by),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    // A long scroll is smoothed over several frames.
    p.h.run_steps(12);
}

/// The numbers of the blocks drawn, top to bottom, and where each is.
fn drawn(p: &Page) -> Vec<(usize, egui::Rect)> {
    let number = |text: &str| text.strip_prefix('p').and_then(|t| t.split_whitespace().next()).and_then(|n| n.parse().ok());
    blocks(&p.h).into_iter().filter_map(|b| Some((number(b.text())?, b.rect))).collect()
}

#[test]
fn a_long_page_draws_what_is_in_sight_wherever_it_is_scrolled() {
    let mut p = Page::new("long-sight", &long_page(400));
    p.h.run();
    let mut met = std::collections::BTreeSet::new();
    for _ in 0..200 {
        let now = drawn(&p);
        assert!(now.len() < 200, "{} drawn", now.len());
        let inside: Vec<&(usize, egui::Rect)> = now.iter().filter(|(_, r)| r.max.y > 60.0 && r.min.y < 600.0).collect();
        // One after the other, with no hole and no overlap.
        for pair in inside.windows(2) {
            assert_eq!(pair[0].0 + 1, pair[1].0);
            assert!(pair[1].1.min.y >= pair[0].1.max.y && pair[1].1.min.y - pair[0].1.max.y < 20.0, "{pair:?}");
        }
        met.extend(inside.iter().map(|b| b.0));
        if met.contains(&399) {
            break;
        }
        scroll(&mut p, -400.0);
    }
    assert_eq!(met.len(), 400, "every block was in sight once");
}

#[test]
fn on_a_long_page_the_caret_is_followed_and_kept_when_it_is_out_of_sight() {
    let mut p = Page::new("long-caret", &long_page(400));
    p.click(0);
    // The keys go through more blocks than fit on the screen.
    for _ in 0..80 {
        p.key(Key::ArrowDown);
    }
    let at = blocks(&p.h).into_iter().find(|b| b.focused).expect("a focused block");
    assert!(at.rect.min.y > 0.0 && at.rect.max.y < 640.0, "{:?}", at.rect);
    // A command far away brings its block into sight.
    let page = p.id().to_owned();
    let read = p.h.state_mut().run_command("page.get", &json!({ "page": page, "format": "blocks" })).unwrap();
    let far = json!({ "page": page, "block": read["blocks"][398]["block"], "from": 0, "to": 0 });
    p.h.state_mut().run_command("select.set", &far).unwrap();
    p.h.run();
    let at = blocks(&p.h).into_iter().find(|b| b.focused).expect("a focused block");
    assert!(at.text().starts_with("p398") && at.rect.min.y > 0.0 && at.rect.max.y < 640.0, "{at:?}");
    // Scrolled away, the caret stays, and typing goes where it is.
    scroll(&mut p, 20_000.0);
    assert!(drawn(&p).iter().any(|b| b.0 == 0));
    p.type_text("Z");
    assert!(p.body().contains("\nZp398 "), "typed at the caret");
    // An open panel stays while its block is out of sight.
    press(&mut p.h, Modifiers::COMMAND, Key::K);
    scroll(&mut p, 20_000.0);
    assert!(p.h.query_by_role(egui::accesskit::Role::TextInput).is_some());
}
