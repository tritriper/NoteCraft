//! Gate 2.3 in the store: a link inside the workspace is never followed (file-format §9.2), the
//! `.md` extension of a page is matched in any case, and a name the OS refuses as too long is its own
//! error (file-format §10).

use notecraft_model::{IdGen, Settings, Workspace as Model};
use notecraft_store::{Project, RelPath, Workspace, format_created};

use crate::support::*;

fn model(name: &str) -> Model {
    let id = IdGen::new().generate().unwrap();
    Model { id, name: Some(name.to_string()), created: format_created(id.timestamp_ms()), settings: Settings::default() }
}

fn rel(s: &str) -> RelPath {
    RelPath::parse(s).unwrap()
}

#[test]
fn count_items_counts_pages_whatever_the_case_of_the_extension() {
    let dir = TempDir::new();
    let ws = Workspace::create(&Project::new(dir.path()), model("n")).unwrap();
    for p in ["pages/a.md", "pages/b.MD", "pages/c.Md", "pages/d.mD", "pages/e.mdx", "pages/f.md.txt"] {
        ws.write(&rel(p), b"x").unwrap();
    }
    assert_eq!(ws.count_items().map(|c| c.pages), Some(4));
}

#[cfg(target_os = "linux")]
#[test]
fn a_name_over_the_os_limit_is_path_too_long_and_nothing_is_written() {
    use notecraft_store::StoreError;
    let dir = TempDir::new();
    let ws = Workspace::create(&Project::new(dir.path()), model("n")).unwrap();
    let long = format!("pages/{}.md", "n".repeat(300));
    let before = tree(dir.path());
    for result in [ws.write(&rel(&long), b"x"), ws.stage(&rel(&long), b"x").map(|_| ())] {
        assert!(matches!(result, Err(StoreError::PathTooLong { .. })), "{result:?}");
    }
    assert!(matches!(ws.read(&rel(&long)), Err(StoreError::PathTooLong { .. })));
    assert_eq!(tree(dir.path()), before);
}

#[cfg(unix)]
mod links {
    use super::*;
    use notecraft_store::StoreError;
    use std::os::unix::fs::symlink;

    /// `pages/link` leads to `pages/real/`, which holds `a.md`; `pages/file.md` leads to `pages/real/a.md`.
    fn linked(dir: &TempDir) -> Workspace {
        let ws = Workspace::create(&Project::new(dir.path()), model("n")).unwrap();
        ws.write(&rel("pages/real/a.md"), b"a").unwrap();
        let root = dir.path().join("notecraft/pages");
        symlink(root.join("real"), root.join("link")).unwrap();
        symlink(root.join("real/a.md"), root.join("file.md")).unwrap();
        ws
    }

    #[test]
    fn a_link_inside_the_workspace_is_listed_as_other_and_its_folder_reads_as_empty() {
        let dir = TempDir::new();
        let ws = linked(&dir);
        let names: Vec<_> = ws.list(&rel("pages")).unwrap().into_iter().map(|(n, k)| (n, k == notecraft_store::EntryKind::Other)).collect();
        assert_eq!(names, vec![("file.md".to_string(), true), ("link".to_string(), true), ("real".to_string(), false)]);
        assert!(ws.list(&rel("pages/link")).unwrap().is_empty(), "never followed");
    }

    #[test]
    fn nothing_is_read_written_removed_or_renamed_through_a_link_inside_the_workspace() {
        let dir = TempDir::new();
        let ws = linked(&dir);
        let before = tree(dir.path());
        for result in [
            ws.read(&rel("pages/link/a.md")).map(|_| ()),
            ws.read(&rel("pages/file.md")).map(|_| ()),
            ws.read_head(&rel("pages/link/a.md"), 10).map(|_| ()),
            ws.write(&rel("pages/link/b.md"), b"b"),
            ws.write(&rel("pages/file.md"), b"b"),
            ws.remove(&rel("pages/link/a.md")),
            ws.remove(&rel("pages/file.md")),
            ws.stage(&rel("pages/link/a.md"), b"b").map(|_| ()),
            ws.rename(&rel("pages/real/a.md"), &rel("pages/link/c.md")),
        ] {
            assert!(matches!(result, Err(StoreError::InvalidPath { .. })), "{result:?}");
        }
        assert_eq!(tree(dir.path()), before, "the link, its target and everything else are as they were");
        // The real folder is still usable by its own name.
        ws.write(&rel("pages/real/b.md"), b"b").unwrap();
        assert_eq!(ws.read(&rel("pages/real/b.md")).unwrap().as_deref(), Some(&b"b"[..]));
    }
}
