//! What is said to a person who does not see the window (US-L1-26): the kind of a block in words,
//! where it stands, and the entry that the arrows mark in a list whose field keeps the focus.

use egui::accesskit::{Live, Role};
use egui::{Context, Id, Ui};

use crate::app::{NotecraftApp, tr};
use crate::editor::{Block, BlockType};

/// The most characters of a block said when it is chosen.
const SAID_OF_A_BLOCK: usize = 60;

/// The kind of a block, in words.
fn kind(block: &Block) -> String {
    match block.kind {
        BlockType::Heading(level) => format!("{} {level}", tr("Heading")),
        BlockType::Bulleted => tr("List item").to_owned(),
        BlockType::Numbered => format!("{} {}", tr("List item"), block.number),
        BlockType::Todo(true) => tr("To-do, ticked").to_owned(),
        BlockType::Todo(false) => tr("To-do, not ticked").to_owned(),
        BlockType::Quote => tr("Quote").to_owned(),
        BlockType::Callout => tr("Callout").to_owned(),
        BlockType::Code => tr("Code").to_owned(),
        BlockType::Toggle => tr("Toggle").to_owned(),
        BlockType::Divider => tr("Divider").to_owned(),
        BlockType::Image => tr("Image").to_owned(),
        BlockType::File => tr("File").to_owned(),
        BlockType::Table => tr("Table").to_owned(),
        BlockType::Raw => tr("Block shown as source").to_owned(),
        BlockType::Paragraph => tr("Paragraph").to_owned(),
    }
}

impl NotecraftApp {
    /// Block `n` in a few words: its kind, and how it starts.
    pub(crate) fn block_said(&self, n: usize) -> Option<String> {
        let block = self.blocks()?.1.get(n)?;
        let kind = kind(block);
        let view = self.view(block);
        let text = if block.kind == BlockType::Table { "" } else { view.text() };
        let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        let start: String = line.chars().take(SAID_OF_A_BLOCK).collect();
        let more = if start.len() < line.len() { "…" } else { "" };
        Some(if start.is_empty() { kind } else { format!("{kind}: {start}{more}") })
    }

    /// The block that holds block `n`, in words: its indent says it to those who see it.
    pub(crate) fn held_in(&self, n: usize) -> Option<&'static str> {
        let blocks = self.blocks()?.1;
        let depth = blocks.get(n).map(|b| b.depth).filter(|d| *d > 0)?;
        let holder = blocks.get(..n)?.iter().rev().find(|b| b.depth < depth)?;
        Some(match holder.kind {
            BlockType::Quote => tr("In a quote."),
            BlockType::Callout => tr("In a callout."),
            BlockType::Toggle => tr("In a toggle."),
            // An item in an item is said by its level.
            _ if blocks.get(n).is_some_and(Block::is_item) => return None,
            _ => tr("In a list item."),
        })
    }
}

/// Makes `ui` a list of choices named `name`.
pub(crate) fn list(ui: &Ui, name: &str) {
    ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
        node.set_role(Role::ListBox);
        node.set_label(name);
    });
}

/// Makes the button `id` an entry of the list. The one marked is said; with `field`, where the
/// person types, it is also read in its place: the arrows chose it.
pub(crate) fn option(ctx: &Context, id: Id, marked: bool, field: Option<Id>) {
    ctx.accesskit_node_builder(id, |node| {
        node.set_role(Role::ListBoxOption);
        node.set_selected(marked);
        if marked {
            node.set_live(Live::Polite);
        }
    });
    if let Some(field) = field.filter(|_| marked) {
        ctx.accesskit_node_builder(field, |node| node.set_active_descendant(id.accesskit_id()));
    }
}
