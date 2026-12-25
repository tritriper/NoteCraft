//! Acceptance tests of US-L1-09, engine half: the link graph, `link.backlinks`, the mentions a
//! rename updates, and what a link of a page points at. Every check reads the files back.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use notecraft_engine::{Actor, CmdError, DirEntry, ErrorCode, FileError, Files, LinkTarget, Registry, Session};
use serde_json::{Value, json};

use crate::support::{DirFiles, TempDir, snapshot};

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params, &Actor::app()).unwrap_or_else(|e| panic!("{id}: {e:?}"))
}

fn fail(s: &mut Session, id: &str, params: Value) -> CmdError {
    s.run(id, &params, &Actor::app()).expect_err(id)
}

struct W {
    dir: TempDir,
    ws: PathBuf,
    s: Session,
}

struct P {
    id: String,
    path: String,
}

impl W {
    fn new() -> W {
        let dir = TempDir::new();
        let mut s = Session::new(Registry::builtin());
        let made = run(&mut s, "workspace.create", json!({ "path": dir.path().to_str().unwrap() }));
        let ws = PathBuf::from(made["path"].as_str().unwrap()).join("notecraft");
        W { dir, ws, s }
    }

    fn page(&mut self, title: &str, markdown: &str) -> P {
        let r = run(&mut self.s, "page.create", json!({ "title": title, "markdown": markdown }));
        P { id: r["page"].as_str().unwrap().into(), path: r["path"].as_str().unwrap().into() }
    }

    fn text(&self, p: &P) -> String {
        std::fs::read_to_string(self.ws.join(&p.path)).unwrap()
    }

    fn body(&self, p: &P) -> String {
        let text = self.text(p);
        text.split_once("\n---\n").map(|(_, b)| b.trim_start_matches('\n').to_string()).unwrap_or(text)
    }

    /// Replaces the body of a page's file, as a change made outside, and reloads.
    fn set_body(&mut self, p: &P, body: &str) {
        let text = self.text(p);
        let (head, _) = text.split_once("\n---\n").unwrap();
        std::fs::write(self.ws.join(&p.path), format!("{head}\n---\n{body}")).unwrap();
        run(&mut self.s, "workspace.rescan", json!({}));
    }

    fn backlinks(&mut self, p: &P) -> Vec<Value> {
        run(&mut self.s, "link.backlinks", json!({ "page": p.id }))["backlinks"].as_array().unwrap().clone()
    }

    fn sources(&mut self, p: &P) -> Vec<String> {
        self.backlinks(p).iter().map(|b| b["page"].as_str().unwrap().to_string()).collect()
    }

    fn target(&mut self, from: &P, dest: &str) -> LinkTarget {
        self.s.link_targets(&from.id, &[dest]).unwrap().remove(0)
    }
}

/// The destination of a link from the root to `p`.
fn to(p: &P) -> &str {
    p.path.strip_prefix("pages/").unwrap()
}

#[test]
fn at_l1_09_a_a_page_that_mentions_another_is_in_its_backlinks_with_a_snippet() {
    let mut w = W::new();
    let b = w.page("Harbour", "about the harbour\n");
    let a = w.page("Script", "");
    let other = w.page("Other", "nothing to see\n");
    w.set_body(&a, &format!("# Scene one\n\n- shoot at [Harbour]({}) at **dawn**\n", to(&b)));
    let found = w.backlinks(&b);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["page"], a.id.as_str());
    assert_eq!(found[0]["title"], "Script");
    assert_eq!(found[0]["snippet"], "shoot at Harbour at dawn");
    assert!(w.backlinks(&other).is_empty() && w.backlinks(&a).is_empty());
    // The link through `text.setLink` counts at once, and leaves with the link.
    let block = run(&mut w.s, "page.get", json!({ "page": other.id, "format": "blocks" }))["blocks"][0]["block"].clone();
    run(&mut w.s, "select.set", json!({ "page": other.id, "block": block, "from": 0, "to": 7 }));
    run(&mut w.s, "text.setLink", json!({ "page": b.id }));
    assert_eq!(w.sources(&b), [other.id.clone(), a.id.clone()]);
    run(&mut w.s, "text.setLink", json!({ "url": null }));
    assert_eq!(w.sources(&b), std::slice::from_ref(&a.id));
    // A trashed source is not listed; restored, it is.
    run(&mut w.s, "page.trash", json!({ "page": a.id }));
    assert!(w.backlinks(&b).is_empty());
    run(&mut w.s, "page.restore", json!({ "page": a.id }));
    assert_eq!(w.sources(&b), std::slice::from_ref(&a.id));
    assert_eq!(fail(&mut w.s, "link.backlinks", json!({ "page": "01ARZ3NDEKTSV4RRFFQ69G5FAV" })).code, ErrorCode::NotFound);
}

#[test]
fn at_l1_09_b_a_rename_updates_the_mentions_in_one_step_and_no_path() {
    let mut w = W::new();
    let b = w.page("Harbour", "see [Harbour](harbour.md)\n");
    let a = w.page("Script", "");
    let c = w.page("Notes", "");
    w.set_body(&a, &format!("[Harbour]({p}) and [the quay]({p}) and `[Harbour]({p})`\n\n[Harbour][h]\n\n[h]: {p} \"Harbour\"\n", p = to(&b)));
    w.set_body(&c, &format!("| where |\n| --- |\n| [**Harbour**]({}#top) |\n", to(&b)));
    let before = snapshot(&w.dir);
    let title = "Old [Port] | *new* \\ <x> `y` &amp;";
    let r = run(&mut w.s, "page.rename", json!({ "page": b.id, "title": title }));
    let mut updated: Vec<&str> = r["updatedMentions"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    updated.sort_unstable();
    let mut want = [a.id.as_str(), c.id.as_str()];
    want.sort_unstable();
    assert_eq!(updated, want);
    // Each mention now reads as the new title; other link texts and every path stay.
    let text = w.body(&a);
    assert!(text.contains(&format!("[the quay]({})", to(&b))), "{text}");
    assert!(text.contains(&format!("`[Harbour]({})`", to(&b))), "{text}");
    assert!(!text.starts_with("[Harbour]") && !text.contains("[Harbour][h]"), "{text}");
    assert_eq!(text.matches(to(&b)).count(), 4, "{text}");
    for (page, links) in [(&a, 2), (&c, 1)] {
        let got = notecraft_md::links::text_links(&w.text(page), 100).unwrap();
        assert_eq!(got.iter().filter(|l| l.text.as_deref() == Some(title)).count(), links, "{}", w.text(page));
    }
    assert!(w.body(&c).contains("[**") && w.body(&c).contains(&format!("]({}#top)", to(&b))), "{}", w.body(&c));
    assert!(w.ws.join(&b.path).is_file(), "the file keeps its name");
    assert!(matches!(w.target(&a, to(&b)), LinkTarget::Page { title: t, .. } if t == title));
    run(&mut w.s, "edit.undo", json!({}));
    assert_eq!(snapshot(&w.dir), before, "one undo takes back the title and every mention");
}

#[test]
fn a_rename_with_no_mention_writes_one_file_and_a_conflicted_linking_page_stops_it() {
    let mut w = W::new();
    let b = w.page("Harbour", "x\n");
    let a = w.page("Script", "");
    w.set_body(&a, &format!("[the quay]({})\n", to(&b)));
    let before = snapshot(&w.dir);
    let r = run(&mut w.s, "page.rename", json!({ "page": b.id, "title": "Port" }));
    assert_eq!(r["updatedMentions"], json!([]));
    let after = snapshot(&w.dir);
    assert_eq!(after.iter().filter(|(k, v)| before.get(*k) != Some(v) && !k.contains(".local/")).count(), 1);

    w.set_body(&a, &format!("<<<<<<< ours\n[Port]({p})\n=======\nx\n>>>>>>> theirs\n", p = to(&b)));
    let before = snapshot(&w.dir);
    let e = fail(&mut w.s, "page.rename", json!({ "page": b.id, "title": "Quay" }));
    assert_eq!(e.code, ErrorCode::Conflict);
    assert_eq!(e.details["path"], a.path.as_str());
    assert_eq!(snapshot(&w.dir), before, "nothing is written");
}

#[test]
fn at_l1_09_c_a_link_to_a_deleted_page_is_broken_and_can_be_pointed_elsewhere() {
    let mut w = W::new();
    let b = w.page("Harbour", "x\n");
    let c = w.page("Quay", "y\n");
    let a = w.page("Script", "");
    w.set_body(&a, &format!("[Harbour]({})\n", to(&b)));
    let dest = to(&b).to_string();
    run(&mut w.s, "page.trash", json!({ "page": b.id }));
    assert!(matches!(w.target(&a, &dest), LinkTarget::Page { trashed: true, .. }));
    run(&mut w.s, "page.delete", json!({ "page": b.id }));
    assert_eq!(w.target(&a, &dest), LinkTarget::Broken);
    assert_eq!(w.target(&a, "https://example.org/x.md"), LinkTarget::Other);
    let block = run(&mut w.s, "page.get", json!({ "page": a.id, "format": "blocks" }))["blocks"][0]["block"].clone();
    run(&mut w.s, "select.set", json!({ "page": a.id, "block": block, "from": 1, "to": 1 }));
    run(&mut w.s, "text.setLink", json!({ "page": c.id }));
    assert_eq!(w.body(&a), format!("[Harbour]({})\n", to(&c)));
    assert_eq!(w.sources(&c), std::slice::from_ref(&a.id));
}

#[test]
fn at_l1_09_d_a_stale_path_with_a_valid_short_id_still_names_the_page() {
    let mut w = W::new();
    let b = w.page("Harbour", "x\n");
    let a = w.page("Script", "");
    let short = to(&b).rsplit('-').next().unwrap();
    let stale = format!("old/place/quay-{}", short.to_uppercase().replace(".MD", ".md"));
    w.set_body(&a, &format!("[there]({stale})\n"));
    assert!(matches!(w.target(&a, &stale), LinkTarget::Page { id, .. } if id == b.id));
    assert_eq!(w.sources(&b), std::slice::from_ref(&a.id));
    // A path in another letter case names no file here, whatever the file system does.
    std::fs::write(w.ws.join("pages/plain.md"), "by hand\n").unwrap();
    run(&mut w.s, "workspace.rescan", json!({}));
    assert!(matches!(w.target(&a, "plain.md"), LinkTarget::Page { .. }));
    assert_eq!(w.target(&a, "Plain.md"), LinkTarget::Broken);
}

/// Counts the whole-file reads of pages.
struct Counting(DirFiles, Arc<AtomicUsize>);

impl Files for Counting {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
        self.0.read(path)
    }
    fn read_head(&self, path: &str, max: usize) -> Result<Option<Vec<u8>>, FileError> {
        if path.ends_with(".md") {
            self.1.fetch_add(1, Ordering::Relaxed);
        }
        self.0.read_head(path, max)
    }
    fn write(&mut self, path: &str, bytes: &[u8]) -> Result<(), FileError> {
        self.0.write(path, bytes)
    }
    fn remove(&mut self, path: &str) -> Result<(), FileError> {
        self.0.remove(path)
    }
    fn list(&self, folder: &str) -> Result<Vec<DirEntry>, FileError> {
        self.0.list(folder)
    }
}

#[test]
fn one_edit_among_ten_thousand_linked_pages_does_not_read_them_all_again() {
    const PAGES: usize = 10_000;
    let dir = TempDir::new();
    let id = |i: usize| format!("01ARZ3NDEKTSV4RRFF{i:08}");
    let name = |i: usize| format!("p{i}-{i:08}.md");
    for i in 0..PAGES {
        let next = (i + 1) % PAGES;
        dir.put(&format!("pages/{}", name(i)), &format!("---\nid: {}\ntitle: P{i}\n---\n[P{next}]({})\n", id(i), name(next)));
    }
    let reads = Arc::new(AtomicUsize::new(0));
    let files = Counting(DirFiles(dir.path().to_path_buf()), reads.clone());
    let mut s = Session::with_files(Registry::builtin(), Box::new(files));
    let backlinks = |s: &mut Session, i: usize| {
        let r = run(s, "link.backlinks", json!({ "page": id(i) }));
        r["backlinks"].as_array().unwrap().iter().map(|b| b["page"].as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    assert_eq!(backlinks(&mut s, 7), [id(6)]);
    assert!(reads.load(Ordering::Relaxed) >= PAGES, "the graph is built once from every page");
    let target = run(&mut s, "page.get", json!({ "page": id(3), "format": "blocks" }))["blocks"][0]["block"].clone();
    run(&mut s, "block.setText", json!({ "page": id(3), "block": target, "markdown": format!("[x]({})", name(7)) }));
    let before = reads.load(Ordering::Relaxed);
    let mut found = backlinks(&mut s, 7);
    found.sort();
    assert_eq!(found, [id(3), id(6)]);
    assert_eq!(s.link_targets(&id(3), &[&name(7)]).unwrap().len(), 1);
    let again = reads.load(Ordering::Relaxed) - before;
    assert!(again < 10, "only the page that changed is read again, not {again}");
}

#[test]
fn hostile_links_are_counted_or_ignored_and_nothing_fails() {
    let mut w = W::new();
    let b = w.page("Harbour", "x\n");
    let a = w.page("Script", "");
    let many = format!("[a]({}) ", to(&b)).repeat(20_000);
    let body = format!(
        "[x](../../../../etc/passwd) [y](%ZZ.md) [z](%00.md) [u](/abs.md) [v](a\\b.md) [w](file:///x.md) []() [e](<>) [n]({n}.md)\n\n{}\n\n{}\n\n{many}\n",
        "[".repeat(5_000),
        "](".repeat(5_000),
        n = "a/".repeat(5_000),
    );
    w.set_body(&a, &body);
    assert_eq!(w.sources(&b), std::slice::from_ref(&a.id));
    for dest in ["../../../../etc/passwd", "%ZZ.md", "%00.md", "/abs.md", "", "#x", &"a/".repeat(5_000), "..", "../x.md?q=1"] {
        w.s.link_targets(&a.id, &[dest]).unwrap();
    }
    run(&mut w.s, "page.rename", json!({ "page": b.id, "title": "]( [ )" }));
    run(&mut w.s, "page.rename", json!({ "page": b.id, "title": "" }));
}

#[test]
fn a_link_to_a_file_that_is_there_and_is_no_page_is_not_broken() {
    let mut w = W::new();
    let a = w.page("Script", "x\n");
    std::fs::write(w.ws.join("README.md"), "read me\n").unwrap();
    std::fs::create_dir_all(w.ws.join(".notes")).unwrap();
    std::fs::write(w.ws.join(".notes/kept.md"), "kept\n").unwrap();
    assert_eq!(w.target(&a, "../README.md"), LinkTarget::File);
    assert_eq!(w.target(&a, "../.notes/kept.md"), LinkTarget::File);
    assert_eq!(w.target(&a, "../readme.md"), LinkTarget::Broken, "exact names only");
    assert_eq!(w.target(&a, "../gone.md"), LinkTarget::Broken);
}

fn notices(r: &Value) -> Vec<String> {
    r["notices"].as_array().into_iter().flatten().map(|n| format!("{} {}", n["code"].as_str().unwrap(), n["path"].as_str().unwrap())).collect()
}

#[test]
fn a_rename_says_which_linking_pages_it_could_not_update() {
    let mut w = W::new();
    let b = w.page("Harbour", "x\n");
    let pages: Vec<P> = ["Latin", "Huge", "Many"].iter().map(|t| w.page(t, "")).collect();
    let link = format!("[Harbour]({})\n", to(&b));
    let head = |p: &P| w.text(p).split_once("\n---\n").map(|(h, _)| format!("{h}\n---\n")).unwrap();
    let latin = [head(&pages[0]).into_bytes(), link.clone().into_bytes(), vec![0xE9, b'\n']].concat();
    let huge = format!("{}{link}{}", head(&pages[1]), "y\n".repeat(6 << 20));
    let many = format!("{}{}\n", head(&pages[2]), "[Harbour](h.md) ".repeat(100_001));
    std::fs::write(w.ws.join(&pages[0].path), &latin).unwrap();
    std::fs::write(w.ws.join(&pages[1].path), &huge).unwrap();
    std::fs::write(w.ws.join(&pages[2].path), &many).unwrap();
    run(&mut w.s, "workspace.rescan", json!({}));
    let r = run(&mut w.s, "page.rename", json!({ "page": b.id, "title": "Port" }));
    assert_eq!(r["updatedMentions"], json!([]));
    let said = notices(&r);
    for p in &pages {
        assert!(said.contains(&format!("mentions_not_updated {}", p.path)), "{}: {said:?}", p.path);
    }
}

#[test]
fn an_emptied_title_keeps_its_mentions_for_the_next_rename() {
    let mut w = W::new();
    let b = w.page("Harbour", "x\n");
    let a = w.page("Script", "");
    w.set_body(&a, &format!("see [Harbour]({})\n", to(&b)));
    run(&mut w.s, "page.rename", json!({ "page": b.id, "title": "" }));
    assert_eq!(w.body(&a), format!("see [Untitled]({})\n", to(&b)));
    run(&mut w.s, "page.rename", json!({ "page": b.id, "title": "Port" }));
    assert_eq!(w.body(&a), format!("see [Port]({})\n", to(&b)));
}

#[test]
fn a_trashed_linking_page_is_updated_and_an_unreadable_one_stops_the_rename() {
    let mut w = W::new();
    let b = w.page("Harbour", "x\n");
    let a = w.page("Script", "");
    w.set_body(&a, &format!("[Harbour]({})\n", to(&b)));
    run(&mut w.s, "page.trash", json!({ "page": a.id }));
    let r = run(&mut w.s, "page.rename", json!({ "page": b.id, "title": "Port" }));
    assert_eq!(r["updatedMentions"], json!([a.id]));
    assert!(w.body(&a).contains("[Port]("));
    std::fs::write(w.ws.join("pages/bad.md"), format!("---\nid: nonsense\n---\n[Port]({})\n", to(&b))).unwrap();
    run(&mut w.s, "workspace.rescan", json!({}));
    let before = snapshot(&w.dir);
    let e = fail(&mut w.s, "page.rename", json!({ "page": b.id, "title": "Quay" }));
    assert_eq!(e.details["path"], "pages/bad.md");
    assert_eq!(snapshot(&w.dir), before);
}

#[test]
fn a_snippet_never_shows_cut_markdown() {
    let mut w = W::new();
    let b = w.page("Harbour", "x\n");
    let a = w.page("Script", "");
    let long = format!("[far](https://example.org/{})", "long/".repeat(60));
    w.set_body(&a, &format!("{long} **then** [Harbour]({}) and {long} again\n", to(&b)));
    let snippet = w.backlinks(&b)[0]["snippet"].as_str().unwrap().to_string();
    assert!(snippet.contains("then Harbour and far"), "{snippet}");
    assert!(!snippet.contains("](") && !snippet.contains("long/") && !snippet.contains("**"), "{snippet}");
}

#[test]
fn many_broken_links_list_their_folder_once() {
    let dir = TempDir::new();
    let links: String = (0..200).map(|i| format!("[x](gone{i}.md) ")).collect();
    dir.put("pages/a.md", &format!("---\nid: 01ARZ3NDEKTSV4RRFF00000001\ntitle: A\n---\n{links}\n"));
    let lists = Arc::new(AtomicUsize::new(0));
    let files = Listing(DirFiles(dir.path().to_path_buf()), lists.clone());
    let s = Session::with_files(Registry::builtin(), Box::new(files));
    let dests: Vec<String> = (0..200).map(|i| format!("gone{i}.md")).collect();
    let asked: Vec<&str> = dests.iter().map(String::as_str).collect();
    s.link_targets("01ARZ3NDEKTSV4RRFF00000001", &asked[..1]).unwrap();
    let before = lists.load(Ordering::Relaxed);
    let found = s.link_targets("01ARZ3NDEKTSV4RRFF00000001", &asked).unwrap();
    assert!(found.iter().all(|t| *t == LinkTarget::Broken));
    let count = lists.load(Ordering::Relaxed) - before;
    assert!(count < 10, "one listing per folder, not {count}");
}

/// Counts the folder listings.
struct Listing(DirFiles, Arc<AtomicUsize>);

impl Files for Listing {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
        self.0.read(path)
    }
    fn write(&mut self, path: &str, bytes: &[u8]) -> Result<(), FileError> {
        self.0.write(path, bytes)
    }
    fn remove(&mut self, path: &str) -> Result<(), FileError> {
        self.0.remove(path)
    }
    fn list(&self, folder: &str) -> Result<Vec<DirEntry>, FileError> {
        self.1.fetch_add(1, Ordering::Relaxed);
        self.0.list(folder)
    }
}

fn listed(w: &mut W, params: Value) -> (Vec<Value>, u64, Option<String>) {
    let r = run(&mut w.s, "link.list", params);
    (r["links"].as_array().unwrap().clone(), r["total"].as_u64().unwrap(), r["cursor"].as_str().map(str::to_string))
}

#[test]
fn at_l1_09_e_link_list_gives_broken_and_trashed_links_with_their_page_block_and_state() {
    let mut w = W::new();
    let gone = w.page("Gone", "");
    let live = w.page("Live", "");
    let a = w.page("Script", "");
    w.set_body(
        &a,
        &format!(
            "one [live]({}) and [web](https://example.org/x.md) and [top](#top)\n\n- first\n- [old](lost%20page.md) item\n\n[*bin*]({}) [ref][r] [file](data.csv) [no file](nothing.pdf) ![picture](gone.png)\n\n[r]: nowhere.md\n",
            to(&live),
            to(&gone)
        ),
    );
    std::fs::write(w.ws.join("pages/data.csv"), "a\n").unwrap();
    run(&mut w.s, "page.trash", json!({ "page": gone.id }));
    let before = snapshot(&w.dir);
    let (links, total, cursor) = listed(&mut w, json!({}));
    assert_eq!((total, cursor), (6, None), "{links:#?}");
    let blocks = run(&mut w.s, "page.get", json!({ "page": a.id, "format": "blocks" }))["blocks"].as_array().unwrap().clone();
    let block_with = |words: &str| blocks.iter().find(|b| b["markdown"].as_str().unwrap().contains(words)).unwrap()["block"].clone();
    let row = |text: &str| links.iter().find(|l| l["text"] == text).unwrap_or_else(|| panic!("{text}: {links:#?}")).clone();
    for (text, words, target, state) in [
        ("live", "[live]", live.id.as_str(), "ok"),
        ("old", "[old]", "lost%20page.md", "broken"),
        ("bin", "[*bin*]", gone.id.as_str(), "trashed"),
        ("ref", "[ref]", "nowhere.md", "broken"),
        ("file", "[file]", "data.csv", "ok"),
        ("no file", "[no file]", "nothing.pdf", "broken"),
    ] {
        let found = row(text);
        assert_eq!(found, json!({ "page": a.id, "block": block_with(words), "text": text, "target": target, "state": state }));
    }
    // In the order they are written, and only the state asked for.
    let texts: Vec<&str> = links.iter().map(|l| l["text"].as_str().unwrap()).collect();
    assert_eq!(texts, ["live", "old", "bin", "ref", "file", "no file"]);
    let (broken, total, _) = listed(&mut w, json!({ "state": "broken", "page": a.id }));
    assert_eq!((broken.len(), total), (3, 3));
    let (trashed, ..) = listed(&mut w, json!({ "state": "trashed" }));
    assert_eq!(trashed.len(), 1);
    assert_eq!(listed(&mut w, json!({ "page": live.id })).1, 0);
    assert_eq!(snapshot(&w.dir), before, "listing writes nothing");
    assert!(!w.s.can_redo());
    // The window reads the same states from the same place.
    assert_eq!(w.target(&a, "nothing.pdf"), LinkTarget::Broken);
    assert_eq!(w.target(&a, "data.csv"), LinkTarget::File);
}

/// A link in a container is in the block a reader finds it in, not in the outer one.
#[test]
fn link_list_names_the_block_inside_a_container() {
    let mut w = W::new();
    let a = w.page("A", "x");
    w.set_body(&a, &IN_CONTAINERS.replace("(T)", "[r]").replacen("[r]", "(gone.md)", 1).replace("end [B][r]", "end [B][r]\n\n[r]: gone.md"));
    let blocks = run(&mut w.s, "page.get", json!({ "page": a.id, "format": "blocks" }))["blocks"].as_array().unwrap().clone();
    let (links, ..) = listed(&mut w, json!({ "page": a.id }));
    let words: Vec<&str> = links
        .iter()
        .map(|l| blocks.iter().find(|b| b["block"] == l["block"]).unwrap_or_else(|| panic!("{l}"))["markdown"].as_str().unwrap())
        .collect();
    let wanted = ["orchid", "tulip", "peony", "dahlia", "crocus", "iris", "end"];
    assert_eq!(words.len(), wanted.len(), "{words:?}");
    for (text, word) in words.iter().zip(wanted) {
        assert!(text.contains(word), "{word}: {text:?}");
    }
}

#[test]
fn link_list_is_paged_and_refuses_what_it_cannot_answer() {
    let mut w = W::new();
    let a = w.page("A", "[one](1.md) [two](2.md) [three](3.md)\n");
    let b = w.page("B", "[four](4.md)\n");
    let (first, total, cursor) = listed(&mut w, json!({ "limit": 2 }));
    assert_eq!((first.len(), total), (2, 4));
    let cursor = cursor.unwrap();
    let (next, _, more) = listed(&mut w, json!({ "limit": 2, "cursor": cursor }));
    assert_eq!(more, None);
    let mut all: Vec<String> = first.iter().chain(&next).map(|l| l["text"].as_str().unwrap().to_string()).collect();
    all.sort();
    assert_eq!(all, ["four", "one", "three", "two"]);
    for params in [
        json!({ "cursor": cursor, "state": "broken" }),
        json!({ "cursor": cursor, "page": b.id }),
        json!({ "cursor": "zz" }),
        json!({ "cursor": "00" }),
        json!({ "limit": 0 }),
        json!({ "limit": 1001 }),
        json!({ "state": "gone" }),
    ] {
        assert_eq!(fail(&mut w.s, "link.list", params.clone()).code, ErrorCode::InvalidParams, "{params}");
    }
    assert_eq!(fail(&mut w.s, "link.list", json!({ "page": "01ARZ3NDEKTSV4RRFFQ69G5FAV" })).code, ErrorCode::NotFound);
    // A trashed page's own links are listed when it is asked for, not with the workspace.
    run(&mut w.s, "page.trash", json!({ "page": b.id }));
    assert_eq!(listed(&mut w, json!({})).1, 3);
    assert_eq!(listed(&mut w, json!({ "page": b.id })).1, 1);
    assert_eq!(listed(&mut w, json!({ "page": a.id })).1, 3);
}

#[test]
fn a_step_taken_back_cannot_be_redone() {
    let mut w = W::new();
    let a = w.page("A", "one\n");
    let before = w.text(&a);
    let block = run(&mut w.s, "page.get", json!({ "page": a.id, "format": "blocks" }))["blocks"][0]["block"].clone();
    run(&mut w.s, "block.setText", json!({ "page": a.id, "block": block, "markdown": "refused" }));
    w.s.take_back(&Actor::app()).unwrap();
    assert_eq!(w.text(&a), before);
    assert!(!w.s.can_redo() && w.s.can_undo(), "the step before it stays");
}

#[test]
fn link_list_keeps_the_block_ids_given_before_and_gives_ids_that_work() {
    let mut w = W::new();
    let first = w.page("First", "mine\n");
    let held = run(&mut w.s, "page.get", json!({ "page": first.id, "format": "blocks" }))["blocks"][0]["block"].clone();
    // More pages than the session remembers reads of.
    for i in 0..600 {
        std::fs::write(w.ws.join(format!("pages/p{i:03}.md")), "[x](gone.md)\n").unwrap();
    }
    run(&mut w.s, "workspace.rescan", json!({}));
    let (links, total, _) = listed(&mut w, json!({ "limit": 600 }));
    assert_eq!((links.len(), total), (600, 600));
    run(&mut w.s, "block.setText", json!({ "page": first.id, "block": held, "markdown": "still here" }));
    for link in [&links[0], &links[599]] {
        run(&mut w.s, "block.setText", json!({ "page": link["page"], "block": link["block"], "markdown": "fixed" }));
    }
}

/// A page with a link to `target`, its words and a heading inside each kind of container, `T`
/// standing for the target's path.
const IN_CONTAINERS: &str = "## Top\n\n> ---\n>\n> in a quote [B](T) orchid\n>\n> ## inner one\n\n> [!TIP]\n> in a callout [B](T) tulip\n\n<details>\n<summary>in a title [B](T) peony</summary>\n\nin a toggle [B](T) dahlia\n\n## inner two\n\n```text\nlet lily: Vec<String>;\n```\n\n</details>\n\n> <details>\n> <summary>[B](T) crocus</summary>\n>\n> - item\n>\n>   under an item [B](T) iris\n>\n> </details>\n\n---\n\n## Last\n\nend [B](T)\n";

#[test]
fn links_in_each_kind_of_container_are_backlinks_and_follow_a_move_and_a_rename() {
    for eol in ["\n", "\r\n"] {
        let mut w = W::new();
        let b = w.page("B", "x");
        let a = w.page("A", "x");
        let body = IN_CONTAINERS.replace("(T)", &format!("({})", to(&b))).replace('\n', eol);
        w.set_body(&a, &body);
        assert_eq!(w.sources(&b), std::slice::from_ref(&a.id));
        let moved_to = w.page("Folder", "x");
        let r = run(&mut w.s, "page.move", json!({ "page": b.id, "parent": moved_to.id }));
        let new = r["path"].as_str().unwrap().strip_prefix("pages/").unwrap().to_string();
        assert_eq!(w.body(&a), body.replace(to(&b), &new), "{eol:?}");
        assert!(r.get("notices").is_none(), "{r}");
        run(&mut w.s, "page.rename", json!({ "page": b.id, "title": "Bee" }));
        let renamed = body.replace(to(&b), &new).replace("[B](", "[Bee](");
        assert_eq!(w.body(&a), renamed, "{eol:?}");
        assert_eq!(w.sources(&b), std::slice::from_ref(&a.id));
    }
}

/// A link reached only through a title, and only through a quote after a divider, still counts.
#[test]
fn a_single_link_in_a_title_or_after_a_rule_in_a_quote_is_a_backlink() {
    for body in ["<details>\n<summary>[B](T)</summary>\n\n</details>\n", "> ---\n>\n> [B](T)\n\n---\n", "---\n[B](T)\n---\n"] {
        let mut w = W::new();
        let b = w.page("B", "x");
        let a = w.page("A", "x");
        w.set_body(&a, &body.replace("(T)", &format!("({})", to(&b))));
        assert_eq!(w.sources(&b), std::slice::from_ref(&a.id), "{body:?}");
    }
}

#[test]
fn link_list_says_every_truncation() {
    let mut w = W::new();
    let a = w.page("A", &format!("[{}](gone.md)\n", "é".repeat(300)));
    let (links, ..) = listed(&mut w, json!({ "page": a.id }));
    let text = links[0]["text"].as_str().unwrap();
    assert!(text.ends_with('…') && text.chars().count() < 300, "{text}");
    // More pages whose links are not held than the answer names.
    let many = "[a](b) ".repeat(100_001);
    for i in 0..23 {
        std::fs::write(w.ws.join(format!("pages/m{i:02}.md")), &many).unwrap();
    }
    run(&mut w.s, "workspace.rescan", json!({}));
    let notices = run(&mut w.s, "link.list", json!({}))["notices"].as_array().unwrap().clone();
    let named = notices.iter().filter(|n| n["code"] == "links_not_listed").count();
    let cut = notices.iter().find(|n| n["code"] == "notices_truncated").unwrap_or_else(|| panic!("{notices:?}"));
    assert_eq!(named + cut["count"].as_u64().unwrap() as usize, 23);
}

#[test]
fn search_outline_and_section_replace_see_the_text_in_each_kind_of_container() {
    let mut w = W::new();
    let a = w.page("A", "x");
    let body = IN_CONTAINERS.replace("](T)", "](t.md)");
    w.set_body(&a, &body);
    for word in ["orchid", "tulip", "peony", "dahlia", "crocus", "iris", "String", "lily"] {
        let found = run(&mut w.s, "search.query", json!({ "text": word }));
        assert_eq!(found["results"].as_array().unwrap().len(), 1, "{word}: {found}");
    }
    // Only top-level headings are sections; those inside containers are not.
    let outline = run(&mut w.s, "page.get", json!({ "page": a.id, "format": "outline" }));
    let headings: Vec<&str> = outline["headings"].as_array().unwrap().iter().map(|h| h["text"].as_str().unwrap()).collect();
    assert_eq!(headings, ["Top", "Last"]);
    let blocks = run(&mut w.s, "page.get", json!({ "page": a.id, "format": "blocks", "section": "Top" }));
    let section = blocks["blocks"].as_array().unwrap();
    for word in ["orchid", "tulip", "peony", "dahlia", "lily", "crocus", "iris"] {
        assert!(section.iter().any(|b| b["markdown"].as_str().is_some_and(|t| t.contains(word))), "{word}: {section:?}");
    }
    assert!(!section.iter().any(|b| b["markdown"].as_str().is_some_and(|t| t.starts_with("end"))));
    let rev = outline["rev"].clone();
    let done = run(&mut w.s, "section.replace", json!({ "page": a.id, "heading": "Top", "markdown": "## Top\n\nnew", "expectedRev": rev }));
    assert_eq!(done["replacedBlocks"].as_u64(), Some(section.len() as u64), "{done}");
    assert_eq!(w.body(&a), "## Top\n\nnew\n\n## Last\n\nend [B](t.md)\n");
}

#[test]
fn a_link_that_two_files_claim_is_listed_as_ambiguous_until_one_is_gone() {
    let mut w = W::new();
    let b = w.page("Harbour", "about\n");
    let moved = to(&b).replacen("harbour", "old-name", 1);
    let a = w.page("Script", "");
    w.set_body(&a, &format!("see [it]({moved})\n"));
    assert_eq!(listed(&mut w, json!({})).0[0]["state"], "ok", "a stale name still leads there");
    // A copy made by a sync tool, under a third name: the link is at neither path.
    let copy = w.ws.join("pages").join(to(&b).replacen("harbour", "copy", 1));
    std::fs::copy(w.ws.join(&b.path), &copy).unwrap();
    run(&mut w.s, "workspace.rescan", json!({}));
    let (links, total, _) = listed(&mut w, json!({ "state": "ambiguous" }));
    assert_eq!((total, links[0]["target"].as_str()), (1, Some(moved.as_str())), "{links:?}");
    assert_eq!(w.target(&a, &moved), LinkTarget::Ambiguous);
    assert_eq!(listed(&mut w, json!({ "state": "broken" })).1, 0);
    std::fs::remove_file(copy).unwrap();
    run(&mut w.s, "workspace.rescan", json!({}));
    assert_eq!(listed(&mut w, json!({ "state": "ambiguous" })).1, 0);
}
