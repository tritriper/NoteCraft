//! `cargo xtask gen-corpus`: a deterministic synthetic workspace (ADR 0012).
//!
//! The same size, counts and seed always give the same bytes: the generator is a small
//! splitmix64 stream, the text is built from a word list written for this purpose, and nothing
//! reads the clock or the environment. The result is a `.craft` project folder holding a
//! workspace: `pages` pages in a tree (fan-out 10) and, when `rows` is not 0, one database with
//! that many rows (file-format.md §2, §5, §6).

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use notecraft_model::{Id, Settings, Workspace as Model};
use notecraft_store::{Project, Workspace};

/// Crockford base-32 digits, as in the id text form.
const DIGITS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CREATED: &str = "2026-01-01T00:00:00Z";
const WORDS: &[&str] = &[
    "harbour", "lantern", "meadow", "ledger", "orchard", "compass", "timber", "river", "signal", "winter", "copper", "garden", "window", "anchor",
    "ribbon", "market", "bridge", "pencil", "summit", "valley", "thread", "engine", "canvas", "island", "morning", "script", "planet", "shadow",
    "quartz", "bakery", "harvest", "journey", "kettle", "lagoon", "marble", "nectar", "paper", "rocket", "saddle", "tunnel",
];

/// A corpus size: how many pages, and how many rows in the one database.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spec {
    pub pages: usize,
    pub rows: usize,
}

impl Spec {
    /// The named sizes. Our own reversible default: the spec fixes only ENF-04's 10,000 pages.
    pub fn named(name: &str) -> Option<Spec> {
        match name {
            "S" => Some(Spec { pages: 100, rows: 0 }),
            "M" => Some(Spec { pages: 10_000, rows: 10_000 }),
            "L" => Some(Spec { pages: 10_000, rows: 100_000 }),
            _ => None,
        }
    }
}

/// splitmix64.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A value below `n` (`n` of 0 gives 0).
    fn below(&mut self, n: usize) -> usize {
        let n = u64::try_from(n).unwrap_or(u64::MAX).max(1);
        usize::try_from(self.next() % n).unwrap_or(0)
    }

    fn word(&mut self) -> &'static str {
        WORDS.get(self.below(WORDS.len())).copied().unwrap_or("word")
    }

    /// A 26-character id text whose first digit keeps it inside 128 bits.
    fn id_text(&mut self) -> String {
        let mut text = String::with_capacity(26);
        for i in 0..26 {
            let limit = if i == 0 { 8 } else { 32 };
            text.push(char::from(DIGITS.get(self.below(limit)).copied().unwrap_or(b'0')));
        }
        text
    }

    fn words(&mut self, count: usize) -> String {
        let mut out = String::new();
        for i in 0..count {
            if i > 0 {
                out.push(' ');
            }
            out.push_str(self.word());
        }
        out
    }
}

/// The text of one page or row: front matter, then a body of varied blocks.
fn page_text(rng: &mut Rng, id: &str, title: &str, row: bool) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "---\nid: {id}\ntitle: {title}\ncreated: {CREATED}");
    if row {
        let status = ["to-do", "doing", "done"].get(rng.below(3)).copied().unwrap_or("to-do");
        let _ = writeln!(s, "status: {status}\nscore: {}", rng.below(1000));
    }
    let _ = write!(s, "---\n\n# {title}\n");
    for _ in 0..(2 + rng.below(5)) {
        let n = 12 + rng.below(40);
        let _ = write!(s, "\n{}.\n", rng.words(n));
        match rng.below(8) {
            0 => {
                let _ = write!(s, "\n- {}\n- {}\n- {}\n", rng.words(3), rng.words(4), rng.words(2));
            }
            1 => {
                let _ = write!(s, "\n> [!note]\n> {}\n", rng.words(8));
            }
            2 => {
                let _ = write!(s, "\n```text\n{}\n```\n", rng.words(5));
            }
            3 => {
                let _ = write!(s, "\n| {} | {} |\n|---|---|\n| {} | {} |\n", rng.word(), rng.word(), rng.word(), rng.word());
            }
            4 => {
                let _ = write!(s, "\n## {}\n", rng.words(3));
            }
            _ => {}
        }
    }
    s
}

fn write_file(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    fs::write(path, text.as_bytes()).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// One generated name: `<slug>-<8 id characters>` and the full id.
fn name(rng: &mut Rng) -> (String, String, String) {
    let id = rng.id_text();
    let n = 2 + rng.below(3);
    let title = rng.words(n);
    let short = id.get(18..).unwrap_or("00000000").to_ascii_lowercase();
    (format!("{}-{short}", title.replace(' ', "-")), id, title)
}

/// Writes the corpus into the project folder `out`, which must not hold a workspace yet.
pub fn generate(spec: Spec, seed: u64, out: &Path) -> Result<(), String> {
    let mut rng = Rng(seed);
    fs::create_dir_all(out).map_err(|e| format!("cannot create {}: {e}", out.display()))?;
    let id = Id::parse(&rng.id_text()).map_err(|e| format!("internal: workspace id: {e}"))?;
    let model = Model { id, name: Some("Synthetic corpus".to_owned()), created: Some(CREATED.to_owned()), settings: Settings::default() };
    let ws = Workspace::create(&Project::new(out), model).map_err(|e| format!("cannot create the workspace in {}: {e}", out.display()))?;
    let pages = ws.dir().join("pages");
    // `folders[i]`: the folder holding the children of page `i`.
    let mut folders: Vec<String> = Vec::with_capacity(spec.pages);
    for i in 0..spec.pages {
        let (slug, id, title) = name(&mut rng);
        let parent = if i < 10 { None } else { folders.get(i / 10 - 1).cloned() };
        let stem = match &parent {
            Some(p) => format!("{p}/{slug}"),
            None => slug,
        };
        write_file(&pages.join(format!("{stem}.md")), &page_text(&mut rng, &id, &title, false))?;
        folders.push(stem);
    }
    if spec.rows > 0 {
        let (slug, id, title) = name(&mut rng);
        let db = pages.join(&slug);
        write_file(&db.join("database.md"), &format!("---\nid: {id}\ntitle: {title}\ncreated: {CREATED}\nkind: database\n---\n\nSynthetic rows.\n"))?;
        for _ in 0..spec.rows {
            let (slug, id, title) = name(&mut rng);
            write_file(&db.join("rows").join(format!("{slug}.md")), &page_text(&mut rng, &id, &title, true))?;
        }
    }
    Ok(())
}
