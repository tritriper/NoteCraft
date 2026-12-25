//! `block.copy` and `block.paste` (commands.md §4, US-L1-23): blocks out as Markdown, and Markdown,
//! HTML or text in as blocks. The system's clipboard is the window's.

use notecraft_md::links::rewrite_link_destinations;
use notecraft_md::{Document, ListKind, TextBlock, Wrap, from_html, shown};
use notecraft_model::Id;
use notecraft_store::digest;
use serde_json::{Map, Value, json};

use super::block::{MARKDOWN_MAX, depth_limit, literal_markdown, open_param, stage, too_deep};
use super::page::invalid;
use super::page_blocks::{At, Content, Node, Open, contents};
use super::tree::LINKS_MAX;
use crate::address::{Address, address, refused_scheme};
use crate::conflicts;
use crate::ctx::Ctx;
use crate::error::{CmdError, CmdResult};
use crate::linkpath;
use crate::registry::{CommandSpec, Handler};
use crate::schema::{Field, Kind, ParamsSchema};
use crate::session::Session;

/// The most blocks one call names.
const BLOCKS_MAX: usize = 10_000;

static COPY_FIELDS: [Field; 2] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field {
        name: "blocks",
        kind: Kind::Array { items: &Kind::Id, max_items: BLOCKS_MAX },
        required: true,
        description: "the blocks, each with what it holds; they are copied in the order of the page",
    },
];
static PASTE_FIELDS: [Field; 6] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field { name: "after", kind: Kind::Id, required: false, description: "the block to put them after; absent: at the end of the page" },
    Field { name: "markdown", kind: Kind::Text { max_bytes: MARKDOWN_MAX }, required: false, description: "Markdown; this, html or text" },
    Field {
        name: "html",
        kind: Kind::Text { max_bytes: MARKDOWN_MAX },
        required: false,
        description: "HTML, as a browser copies it; nothing it names is fetched",
    },
    Field {
        name: "text",
        kind: Kind::Text { max_bytes: MARKDOWN_MAX },
        required: false,
        description: "plain text: a paragraph for each part between blank lines, shown as it is",
    },
    Field {
        name: "expectedRev",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "refuse when the page changed since this revision",
    },
];

/// What the last `block.copy` of the session gave, so that its links still lead to the same files
/// in a page of another folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Copied {
    digest: String,
    folder: String,
}

/// What a reader sees of a block, as lines of plain text.
fn plain(content: &Content, number: usize) -> String {
    let seen = |text: &str| shown(text, "").text().to_string();
    match content {
        Content::Text(TextBlock { text, .. }) => seen(text),
        Content::Item { kind: ListKind::Numbered, text } => format!("{number}. {}", seen(text)),
        Content::Item { kind: ListKind::Todo(true), text } => format!("[x] {}", seen(text)),
        Content::Item { kind: ListKind::Todo(false), text } => format!("[ ] {}", seen(text)),
        Content::Item { text, .. } => format!("- {}", seen(text)),
        Content::Box { wrap: Wrap::Toggle { title }, .. } => seen(title),
        Content::Box { text, .. } => seen(text),
        Content::Code(code) => code.code.trim_end_matches('\n').to_string(),
        Content::Table(t) => (0..t.rows())
            .map(|r| (0..t.columns()).map(|c| seen(&t.cell(r, c).unwrap_or_default())).collect::<Vec<_>>().join("\t"))
            .collect::<Vec<_>>()
            .join("\n"),
        Content::Media(m) => m.text.clone(),
        Content::Divider => "---".to_string(),
        Content::Raw(source) => source.clone(),
    }
}

/// The places of the blocks `ids` names, without those another one holds, in page order.
fn chosen(open: &Open, ids: &[Value]) -> Result<Vec<usize>, CmdError> {
    let mut places = Vec::with_capacity(ids.len());
    for id in ids {
        let one = Map::from_iter([("blocks".to_string(), id.clone())]);
        places.push(open.find(&one, "blocks")?);
    }
    places.sort_unstable();
    places.dedup();
    let mut out: Vec<usize> = Vec::new();
    let mut end = 0;
    for at in places {
        if at >= end {
            out.push(at);
            end = open.subtree_end(at);
        }
    }
    Ok(out)
}

fn copy(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let open = open_param(ctx, p, false)?;
    let ids = p.get("blocks").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    let tops = chosen(&open, ids)?;
    if tops.is_empty() {
        return Err(invalid("blocks", "name at least one block"));
    }
    let mut nodes = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    // The number of the next item at each depth.
    let mut numbers: Vec<usize> = Vec::new();
    for top in tops {
        let base = open.node(top).map_or(0, |n| n.depth);
        numbers.truncate(usize::from(nodes.last().is_some_and(|n: &Node| n.content.is_item())));
        for node in open.nodes.get(top..open.subtree_end(top)).unwrap_or(&[]) {
            let depth = node.depth.saturating_sub(base);
            let at = usize::from(depth);
            if node.content.is_item() {
                numbers.resize(at + 1, 0);
            } else {
                numbers.truncate(at);
            }
            let counts = matches!(node.content, Content::Item { kind: ListKind::Numbered, .. });
            let number = numbers.get_mut(at).map_or(0, |n| {
                *n = if counts { *n + 1 } else { 0 };
                *n
            });
            let text = plain(&node.content, number);
            let indent = "  ".repeat(at);
            let text = text.lines().map(|l| format!("{indent}{l}")).collect::<Vec<_>>().join("\n");
            // Items follow each other; other blocks are apart.
            let follows = node.content.is_item() && nodes.last().is_some_and(|n: &Node| n.content.is_item());
            if !lines.is_empty() && !follows {
                lines.push(String::new());
            }
            lines.push(text);
            nodes.push(Node::new(node.id, depth, node.content.clone()));
        }
    }
    let alone = Open::new(open.page.clone(), String::new(), Document::parse(""), nodes);
    let markdown = alone.render("blocks")?.trim_end_matches('\n').to_string();
    let folder = linkpath::folder_of(&open.page.path).to_string();
    ctx.session().edit_state().borrow_mut().copied = Some(Copied { digest: digest(markdown.as_bytes()), folder });
    Ok(json!({ "markdown": markdown, "text": lines.join("\n") }))
}

/// `markdown` as it means the same in the folder `to`, when it is what this session copied last from
/// a page of another folder.
fn rebased(ctx: &Ctx<'_>, markdown: String, to: &str) -> String {
    let copied = ctx.session().edit_state().borrow().copied.clone();
    let Some(from) = copied.filter(|c| c.folder != to && c.digest == digest(markdown.trim_end_matches('\n').as_bytes())) else { return markdown };
    let mut moved = |dest: &str| {
        if address(dest) != Address::Local {
            return None;
        }
        let found = linkpath::parse(dest)?;
        let named = linkpath::join(&from.folder, &found.path)?;
        let after = dest.find(['?', '#']).and_then(|i| dest.get(i..)).unwrap_or("");
        (!found.path.is_empty()).then(|| format!("{}{after}", linkpath::write(&linkpath::relative(to, &named), true)))
    };
    rewrite_link_destinations(&markdown, LINKS_MAX, &mut moved).ok().flatten().unwrap_or(markdown)
}

fn paste(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let text = |name: &str| p.get(name).and_then(Value::as_str);
    let mut open = open_param(ctx, p, true)?;
    let unix = |s: &str| s.replace("\r\n", "\n").replace('\r', "\n");
    // Blocks of Markdown, or paragraphs that show the text as it is.
    let markdown_blocks = |m: &str| contents(&Document::parse_fragment(m));
    let paragraphs = |t: &str| -> Vec<Node> {
        let parts = literal_markdown(t).into_iter().filter(|p| !p.is_empty());
        parts.map(|p| Node::new(Id::from_bytes([0; 16]), 0, Content::paragraph(p))).collect()
    };
    let (field, given, read) = match (text("markdown"), text("html"), text("text")) {
        (Some(m), None, None) => {
            let m = rebased(ctx, unix(m), linkpath::folder_of(&open.page.path));
            let read = markdown_blocks(&m);
            ("markdown", m, read)
        }
        (None, Some(h), None) => {
            let m = from_html(h, &|a| refused_scheme(a).is_some());
            let read = markdown_blocks(&m);
            ("html", m, read)
        }
        (None, None, Some(t)) => {
            let t = unix(t);
            let read = paragraphs(&t);
            ("text", t, read)
        }
        _ => return Err(invalid("markdown", "give markdown, html or text, one of them")),
    };
    if conflicts::marked(given.as_bytes()) {
        return Err(invalid(field, "the text holds conflict markers").with_detail("reason", "conflictMarkers"));
    }
    if read.is_empty() || read.iter().all(|n| n.content == Content::paragraph(String::new())) {
        return Err(invalid(field, "there is nothing to paste").with_detail("reason", "empty"));
    }
    let only_items = read.iter().all(|n| n.depth > 0 || n.content.is_item());
    let (at, base) = match p.get("after") {
        None => (open.nodes.len(), 0),
        Some(_) => {
            let mut after = open.find(p, "after")?;
            // What is no item ends the list: it goes after the whole of it.
            while !only_items
                && open.node(after).is_some_and(|n| n.content.is_item())
                && let Some(up) = open.parent(after).filter(|u| open.node(*u).is_some_and(|n| n.content.is_item()))
            {
                after = up;
            }
            (open.subtree_end(after), open.node(after).map_or(0, |n| n.depth))
        }
    };
    // Items pasted in a list join it.
    let near = at.checked_sub(1).and_then(|i| open.nodes.get(..=i)).and_then(|n| n.iter().rev().find(|n| n.depth <= base));
    let list = near.and_then(|n| match &n.content {
        Content::Item { kind, .. } => Some((*kind == ListKind::Numbered, n.at)),
        _ => None,
    });
    let mut nodes = Vec::with_capacity(read.len());
    let mut tops: Vec<Id> = Vec::new();
    for found in read {
        let depth = found.depth.saturating_add(base);
        if depth > depth_limit(&found.content) {
            return Err(too_deep(field));
        }
        let mut node = Node::new(ctx.new_id()?, depth, found.content);
        if let (Content::Item { kind, .. }, Some((numbered, at))) = (&node.content, list)
            && only_items
            && found.depth == 0
            && (depth > 0 || (*kind == ListKind::Numbered) == numbered)
        {
            node.at = at.map(|a| At { item: None, ..a });
        }
        if found.depth == 0 {
            tops.push(node.id);
        }
        nodes.push(node);
    }
    let at = at.min(open.nodes.len());
    open.nodes.splice(at..at, nodes);
    let rev = stage(ctx, &mut open, field)?;
    Ok(json!({ "blocks": tops.iter().map(Id::to_string).collect::<Vec<_>>(), "rev": rev }))
}

fn enabled(_: &Session) -> Option<&'static str> {
    None
}

pub(crate) fn specs() -> [CommandSpec; 2] {
    let spec = |id, label, location, params, mutates, run| CommandSpec {
        id,
        label,
        location,
        shortcut: None,
        params: ParamsSchema(params),
        mutates,
        enabled,
        run: Handler::Apply(run),
    };
    [
        spec("block.copy", "Copy blocks", "Block › Copy", &COPY_FIELDS, false, copy),
        spec("block.paste", "Paste blocks", "Block › Paste", &PASTE_FIELDS, true, paste),
    ]
}
