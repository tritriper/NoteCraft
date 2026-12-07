//! `cargo xtask gen-corpus`: a deterministic synthetic workspace (ADR 0012).
//!
//! The same size, counts and seed always give the same bytes: the generator is a small
//! splitmix64 stream, the text is built from a word list written for this purpose, and nothing
//! reads the clock or the environment. The result is a `.craft` project folder holding a
//! workspace: `pages` pages in a tree (fan-out 10) and, when `rows` is not 0, one database with
//! that many rows of 12 properties (file-format.md §2, §5, §6).
//!
//! The generator writes every file through a [`Sink`]: [`DiskSink`] creates the workspace and the
//! files, [`HashSink`] only tallies them (file count, bytes, an order-free digest), so corpus M can
//! be generated twice in memory to prove determinism. Page sizes follow a log-normal law computed
//! in integers (no libm: the same bytes on every OS); the first pages are pathological files.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use notecraft_model::{Id, Settings, Workspace as Model};
use notecraft_store::{Project, Workspace};

/// Crockford base-32 digits, as in the id text form.
const DIGITS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CREATED: &str = "2026-01-01T00:00:00Z";
const WORDS: &[&str] = &[
    "harbour", "lantern", "meadow", "ledger", "orchard", "compass", "timber", "river", "signal", "winter", "copper", "garden", "window", "anchor",
    "ribbon", "market", "bridge", "pencil", "summit", "valley", "thread", "engine", "canvas", "island", "morning", "script", "planet", "shadow",
    "quartz", "bakery", "harvest", "journey", "kettle", "lagoon", "marble", "nectar", "paper", "rocket", "saddle", "tunnel", "beacon", "cabin",
    "dune", "ember", "fjord", "glacier", "hollow", "iris", "juniper", "knoll", "loom", "mist", "north", "oasis", "pebble", "quill", "reef", "spruce",
    "tide", "umber", "vessel", "willow", "yarn", "zephyr",
];
const MIB: usize = 1 << 20;
/// `1024 * 2^(r / 16)` for `r` in 0..16.
const POW2_16THS: [u64; 16] = [1024, 1069, 1117, 1166, 1218, 1272, 1328, 1387, 1448, 1512, 1579, 1649, 1722, 1798, 1878, 1961];
/// Pages 0 to this number minus one are pathological files.
const PATHOLOGICAL: usize = 7;

/// A corpus size: how many pages, and how many rows in the one database.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spec {
    pub pages: usize,
    pub rows: usize,
}

impl Spec {
    /// The named sizes of the spec (US-L0-12, gate-1.7).
    pub fn named(name: &str) -> Option<Spec> {
        match name {
            "S" => Some(Spec { pages: 1_000, rows: 10_000 }),
            "M" => Some(Spec { pages: 10_000, rows: 100_000 }),
            "L" => Some(Spec { pages: 50_000, rows: 500_000 }),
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

    /// A page size in bytes: log-normal, median 2 KiB, sigma 1.3, clamped to 64 B ..= 1 MiB. The
    /// normal deviate is the sum of 12 uniforms and the power of two a table, all in integers.
    fn page_size(&mut self) -> usize {
        let z: i64 = (0..12).map(|_| i64::try_from(self.below(1025)).unwrap_or(0)).sum::<i64>() - 6144;
        let sixteenths = z * 30 / 1024;
        let shift = sixteenths.div_euclid(16);
        let rem = usize::try_from(sixteenths.rem_euclid(16)).unwrap_or(0);
        let base = 2048u64 * POW2_16THS.get(rem).copied().unwrap_or(1024) / 1024;
        let size = if shift >= 0 { base << shift.min(20) } else { base >> (-shift).min(20) };
        usize::try_from(size).unwrap_or(MIB).clamp(64, MIB)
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

/// Where the generated files go. Paths are relative to the workspace folder, with `/`.
pub trait Sink {
    /// Called once, first, with the workspace manifest data.
    fn workspace(&mut self, model: Model) -> Result<(), String>;
    fn file(&mut self, rel: &str, data: &[u8]) -> Result<(), String>;
    fn tally(&self) -> &Tally;
}

/// File count, byte count and a digest that does not depend on the order of the files: the
/// wrapping sum of FNV-1a 64 over `path NUL content`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    files: u64,
    bytes: u64,
    digest: u64,
}

impl Tally {
    fn add(&mut self, rel: &str, data: &[u8]) {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in rel.as_bytes().iter().chain(&[0]).chain(data) {
            h = (h ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
        self.files += 1;
        self.bytes += u64::try_from(data.len()).unwrap_or(0);
        self.digest = self.digest.wrapping_add(h);
    }

    /// `files=N bytes=B digest=HEX`.
    pub fn line(&self) -> String {
        format!("files={} bytes={} digest={:016x}", self.files, self.bytes, self.digest)
    }
}

/// Tallies the files and drops them.
#[derive(Default)]
pub struct HashSink(Tally);

impl Sink for HashSink {
    fn workspace(&mut self, _: Model) -> Result<(), String> {
        Ok(())
    }
    fn file(&mut self, rel: &str, data: &[u8]) -> Result<(), String> {
        self.0.add(rel, data);
        Ok(())
    }
    fn tally(&self) -> &Tally {
        &self.0
    }
}

/// Creates the workspace in a project folder and writes the files below it.
pub struct DiskSink {
    project: PathBuf,
    dir: Option<PathBuf>,
    tally: Tally,
}

impl DiskSink {
    /// The project folder `out`, which must not hold a workspace yet.
    pub fn new(out: &Path) -> DiskSink {
        DiskSink { project: out.to_path_buf(), dir: None, tally: Tally::default() }
    }
}

impl Sink for DiskSink {
    fn workspace(&mut self, model: Model) -> Result<(), String> {
        fs::create_dir_all(&self.project).map_err(|e| format!("cannot create {}: {e}", self.project.display()))?;
        let ws = Workspace::create(&Project::new(&self.project), model)
            .map_err(|e| format!("cannot create the workspace in {}: {e}", self.project.display()))?;
        self.dir = Some(ws.dir().to_path_buf());
        Ok(())
    }
    fn file(&mut self, rel: &str, data: &[u8]) -> Result<(), String> {
        let dir = self.dir.as_ref().ok_or("internal: file before workspace")?;
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        fs::write(&path, data).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        self.tally.add(rel, data);
        Ok(())
    }
    fn tally(&self) -> &Tally {
        &self.tally
    }
}

/// The front matter of a page or row, and its title heading.
fn front_matter(id: &str, title: &str, extra: &str) -> String {
    format!("---\nid: {id}\ntitle: {title}\ncreated: {CREATED}\n{extra}---\n\n# {title}\n")
}

/// A database row with its twelve properties.
fn row_text(rng: &mut Rng, id: &str, title: &str) -> String {
    const STATUS: [&str; 4] = ["to-do", "doing", "review", "done"];
    let mut p = String::new();
    let status = STATUS.get(rng.below(4)).copied().unwrap_or("to-do");
    let _ = writeln!(p, "status: {status}\npriority: {}\nscore: {}\nowner: {}", 1 + rng.below(5), rng.below(1000), rng.word());
    let _ =
        writeln!(p, "due: 2026-{:02}-{:02}\ntags: [{}, {}]\neffort: {}", 1 + rng.below(12), 1 + rng.below(28), rng.word(), rng.word(), rng.below(40));
    let _ = writeln!(p, "area: {}\nestimate: {}.{}\ndone: {}", rng.word(), rng.below(20), rng.below(10), rng.below(2) == 1);
    let _ = writeln!(p, "url: https://example.com/{}/{}\nnote: {}", rng.word(), rng.below(100_000), rng.words(4));
    let mut s = front_matter(id, title, &p);
    let n = 8 + rng.below(12);
    let _ = write!(s, "\n{}.\n", rng.words(n));
    s
}

/// One block after a paragraph, chosen at random.
fn extra_block(rng: &mut Rng, s: &mut String) {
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

fn link(rng: &mut Rng, s: &mut String, earlier: &[String]) {
    if let Some(target) = earlier.get(rng.below(earlier.len())) {
        let text = rng.words(2);
        let _ = write!(s, "\nSee [{text}]({target}.md).\n");
    }
}

/// A page of about `target` bytes with 3 to 7 links to `earlier` pages (their paths).
fn page_text(rng: &mut Rng, id: &str, title: &str, target: usize, earlier: &[String]) -> String {
    let mut s = front_matter(id, title, "");
    let mut links = if earlier.is_empty() { 0 } else { 3 + rng.below(5) };
    while s.len() < target {
        let n = 12 + rng.below(40);
        let text = rng.words(n);
        let _ = write!(s, "\n{text}.\n");
        extra_block(rng, &mut s);
        if links > 0 && rng.below(3) == 0 {
            link(rng, &mut s, earlier);
            links -= 1;
        }
    }
    for _ in 0..links {
        link(rng, &mut s, earlier);
    }
    s
}

/// The pathological pages, by number.
fn pathological(n: usize, rng: &mut Rng, id: &str, title: &str) -> String {
    let head = front_matter(id, title, "");
    match n {
        0 => String::new(),
        1 => {
            let mut s = head;
            while s.len() < MIB + 200 {
                let text = rng.words(40);
                let _ = writeln!(s, "\n{text}.");
            }
            s.truncate(MIB + 200);
            s
        }
        2 => {
            let mut s = head;
            for depth in 1..=400 {
                let _ = writeln!(s, "{} level {depth}", ">".repeat(depth));
            }
            for depth in 0..300 {
                let _ = writeln!(s, "{}- item {depth}", "  ".repeat(depth));
            }
            s
        }
        3 => format!("{head}\n{}\n", rng.words(20_000)),
        4 => {
            let text = rng.words(30);
            format!(
                "{head}\ne\u{301} \u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{645}\u{631}\u{62d}\u{628}\u{627} \u{1f469}\u{200d}\u{1f4bb} \u{feff}zero\u{200b}width \
                 \u{1d11e} \u{ff21}\u{ff22} \u{202e}reversed\u{202c} {text}\n"
            )
        }
        5 => {
            let (a, b, c) = (rng.words(30), rng.words(3), rng.words(3));
            format!("{head}\n{a}.\n\n- {b}\n- {c}\n").replace('\n', "\r\n")
        }
        _ => format!("{head}\n   \n\t\n\n\n   \n"),
    }
}

/// One generated name: the slug (words and the index, so it is unique), the id and the title.
fn name(rng: &mut Rng, index: usize) -> (String, String, String) {
    let id = rng.id_text();
    let n = 2 + rng.below(3);
    let title = rng.words(n);
    (format!("{}-{index}", title.replace(' ', "-")), id, title)
}

/// Streams the corpus into `sink`.
pub fn generate(spec: Spec, seed: u64, sink: &mut dyn Sink) -> Result<(), String> {
    let mut rng = Rng(seed);
    let id = Id::parse(&rng.id_text()).map_err(|e| format!("internal: workspace id: {e}"))?;
    sink.workspace(Model { id, name: Some("Synthetic corpus".to_owned()), created: Some(CREATED.to_owned()), settings: Settings::default() })?;
    // `stems[i]`: the path of page `i` without `.md`, also the folder holding its children.
    let mut stems: Vec<String> = Vec::with_capacity(spec.pages);
    for i in 0..spec.pages {
        let (slug, id, title) = name(&mut rng, i);
        let parent = if i < 10 { None } else { stems.get(i / 10 - 1) };
        let stem = match parent {
            Some(p) => format!("{p}/{slug}"),
            None => slug,
        };
        let text = if i < PATHOLOGICAL {
            pathological(i, &mut rng, &id, &title)
        } else {
            let target = rng.page_size();
            page_text(&mut rng, &id, &title, target, &stems)
        };
        sink.file(&format!("pages/{stem}.md"), text.as_bytes())?;
        stems.push(stem);
    }
    if spec.rows > 0 {
        let (slug, id, title) = name(&mut rng, spec.pages);
        let db = format!("pages/{slug}");
        let head = format!("---\nid: {id}\ntitle: {title}\ncreated: {CREATED}\nkind: database\n---\n\nSynthetic rows.\n");
        sink.file(&format!("{db}/database.md"), head.as_bytes())?;
        for i in 0..spec.rows {
            let (slug, id, title) = name(&mut rng, i);
            sink.file(&format!("{db}/rows/{slug}.md"), row_text(&mut rng, &id, &title).as_bytes())?;
        }
    }
    Ok(())
}
