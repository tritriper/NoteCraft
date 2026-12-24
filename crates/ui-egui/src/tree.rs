//! The page tree as the window holds it: parsed from `page.list`, flattened into the visible rows,
//! and the keyboard rules over those rows (AT-L1-02-d). Nothing here changes a page: a rule only
//! says which command to run (rule 14).

use std::collections::{HashMap, HashSet};

use serde_json::Value;

/// `page.list` nests this deep at most (the command's own limit).
pub const DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub id: String,
    pub title: String,
    /// The page's emoji, when it has one.
    pub icon: Option<String>,
    pub trashed: bool,
    pub children: Vec<Node>,
}

/// One visible row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub title: String,
    pub icon: Option<String>,
    pub depth: usize,
    pub has_children: bool,
    pub expanded: bool,
    pub parent: Option<String>,
}

/// What a key asks of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Move the cursor (and focus) to this page.
    Goto(String),
    Expand(String),
    Collapse(String),
    Open(String),
    /// `page.move` with `after` (a sibling) or `before`.
    MoveAfter {
        page: String,
        sibling: String,
    },
    MoveBefore {
        page: String,
        sibling: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Home,
    End,
    ReorderUp,
    ReorderDown,
}

#[derive(Debug, Default)]
pub struct Tree {
    pub roots: Vec<Node>,
    pub expanded: HashSet<String>,
    pub cursor: Option<String>,
    /// The pages shown with a conflict badge.
    pub conflicted: HashSet<String>,
}

fn nodes(items: &Value, depth: usize) -> Vec<Node> {
    if depth > DEPTH + 1 {
        return Vec::new();
    }
    items
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|i| {
                    Some(Node {
                        id: i.get("id")?.as_str()?.to_owned(),
                        title: i.get("title").and_then(Value::as_str).unwrap_or("").to_owned(),
                        icon: i.get("icon").and_then(Value::as_str).map(str::to_owned),
                        trashed: i.get("trashed").and_then(Value::as_bool).unwrap_or(false),
                        children: i.get("children").map(|c| nodes(c, depth + 1)).unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One row per id: files that carry the same id are one page of the tree (the page view names
/// them all), and what lies below any of them is below that row.
fn single(mut list: Vec<Node>) -> Vec<Node> {
    /// The children of the repeated rows, by the id they go under.
    type Extra = HashMap<String, Vec<Node>>;
    fn prune(list: &mut Vec<Node>, seen: &mut HashSet<String>, extra: &mut Extra) {
        list.retain_mut(|n| {
            let first = seen.insert(n.id.clone());
            if first {
                prune(&mut n.children, seen, extra);
            } else if !n.children.is_empty() {
                extra.entry(n.id.clone()).or_default().append(&mut n.children);
            }
            first
        });
    }
    /// Whether it attached anything.
    fn attach(list: &mut [Node], seen: &mut HashSet<String>, extra: &mut Extra) -> bool {
        let mut any = false;
        for n in list {
            if let Some(mut children) = extra.remove(&n.id) {
                any = true;
                prune(&mut children, seen, extra);
                n.children.append(&mut children);
            }
            any |= attach(&mut n.children, seen, extra);
        }
        any
    }
    let (mut seen, mut extra) = (HashSet::new(), Extra::new());
    prune(&mut list, &mut seen, &mut extra);
    // A repeated row can lie below one that the walk has passed already: walk again for those,
    // while a walk still attaches one.
    while !extra.is_empty() && attach(&mut list, &mut seen, &mut extra) {}
    list
}

fn count(list: &[Node]) -> usize {
    list.iter().map(|n| 1 + count(&n.children)).sum()
}

fn find<'a>(list: &'a [Node], id: &str) -> Option<&'a Node> {
    list.iter().find_map(|n| if n.id == id { Some(n) } else { find(&n.children, id) })
}

fn collect_trashed(list: &[Node], out: &mut Vec<(String, String)>) {
    for n in list {
        if n.trashed {
            out.push((n.id.clone(), n.title.clone()));
        }
        collect_trashed(&n.children, out);
    }
}

impl Tree {
    pub fn set(&mut self, items: &Value) {
        self.roots = single(nodes(items, 0));
        let live = |id: &String| find(&self.roots, id).is_some();
        let keep: HashSet<String> = self.expanded.iter().filter(|i| live(i)).cloned().collect();
        self.expanded = keep;
        if self.cursor.as_ref().is_none_or(|c| find(&self.roots, c).is_none()) {
            self.cursor = self.roots.first().map(|n| n.id.clone());
        }
    }

    /// The trashed pages of a tree listed with `includeTrashed`: id and title.
    pub fn trashed(items: &Value) -> Vec<(String, String)> {
        let mut out = Vec::new();
        collect_trashed(&nodes(items, 0), &mut out);
        out
    }

    pub fn len(&self) -> usize {
        count(&self.roots)
    }

    pub fn title_of(&self, id: &str) -> Option<&str> {
        find(&self.roots, id).map(|n| n.title.as_str())
    }

    pub fn icon_of(&self, id: &str) -> Option<&str> {
        find(&self.roots, id).and_then(|n| n.icon.as_deref())
    }

    /// The page named by a full id, or by a short id (8 or more characters at either end).
    pub fn resolve(&self, query: &str) -> Option<String> {
        let q = query.to_ascii_lowercase();
        let mut hits = Vec::new();
        fn walk(list: &[Node], q: &str, hits: &mut Vec<String>) {
            for n in list {
                let id = n.id.to_ascii_lowercase();
                if id == q || (q.len() >= 8 && (id.starts_with(q) || id.ends_with(q))) {
                    hits.push(n.id.clone());
                }
                walk(&n.children, q, hits);
            }
        }
        walk(&self.roots, &q, &mut hits);
        if hits.len() == 1 { hits.pop() } else { None }
    }

    /// Whether `id` is `ancestor` itself or lies below it.
    pub fn within(&self, ancestor: &str, id: &str) -> bool {
        find(&self.roots, ancestor).is_some_and(|n| n.id == id || find(&n.children, id).is_some())
    }

    pub fn rows(&self) -> Vec<Row> {
        fn walk(list: &[Node], depth: usize, parent: Option<&str>, expanded: &HashSet<String>, out: &mut Vec<Row>) {
            for n in list {
                let open = expanded.contains(&n.id) && !n.children.is_empty();
                out.push(Row {
                    id: n.id.clone(),
                    title: n.title.clone(),
                    icon: n.icon.clone(),
                    depth,
                    has_children: !n.children.is_empty(),
                    expanded: open,
                    parent: parent.map(str::to_owned),
                });
                if open {
                    walk(&n.children, depth + 1, Some(&n.id), expanded, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.roots, 0, None, &self.expanded, &mut out);
        out
    }

    fn siblings(&self, parent: Option<&str>) -> &[Node] {
        match parent {
            None => &self.roots,
            Some(p) => find(&self.roots, p).map_or(&[][..], |n| &n.children[..]),
        }
    }

    /// What `key` does with the cursor on `row` among `rows`.
    pub fn step(&self, rows: &[Row], row: &Row, key: Key) -> Option<Step> {
        let at = rows.iter().position(|r| r.id == row.id)?;
        match key {
            Key::Up => at.checked_sub(1).and_then(|i| rows.get(i)).map(|r| Step::Goto(r.id.clone())),
            Key::Down => rows.get(at + 1).map(|r| Step::Goto(r.id.clone())),
            Key::Home => rows.first().map(|r| Step::Goto(r.id.clone())),
            Key::End => rows.last().map(|r| Step::Goto(r.id.clone())),
            Key::Right if row.has_children && !row.expanded => Some(Step::Expand(row.id.clone())),
            Key::Right => rows.get(at + 1).filter(|r| r.parent.as_deref() == Some(row.id.as_str())).map(|r| Step::Goto(r.id.clone())),
            Key::Left if row.expanded => Some(Step::Collapse(row.id.clone())),
            Key::Left => row.parent.clone().map(Step::Goto),
            Key::Enter => Some(Step::Open(row.id.clone())),
            Key::ReorderDown | Key::ReorderUp => {
                let sibs = self.siblings(row.parent.as_deref());
                let i = sibs.iter().position(|n| n.id == row.id)?;
                if key == Key::ReorderDown {
                    sibs.get(i + 1).map(|s| Step::MoveAfter { page: row.id.clone(), sibling: s.id.clone() })
                } else {
                    i.checked_sub(1).and_then(|j| sibs.get(j)).map(|s| Step::MoveBefore { page: row.id.clone(), sibling: s.id.clone() })
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(id: &str, title: &str, children: Vec<Value>) -> Value {
        json!({ "id": id, "title": title, "children": children })
    }

    // A repeated row found while attaching can belong under a row the walk has passed.
    #[test]
    fn no_row_is_lost_below_repeated_ids() {
        let mut tree = Tree::default();
        tree.set(&json!([
            node("x", "X", vec![node("o", "Own", vec![])]),
            node("a", "A", vec![]),
            node("a", "B", vec![node("x", "X again", vec![node("k", "K", vec![])])]),
        ]));
        tree.expanded = ["x", "a"].map(String::from).into();
        assert_eq!(tree.rows().iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["x", "o", "k", "a"]);
    }
}
