//! The window driven from outside (US-L1-29): `ui.click`, `ui.key` and `ui.text` put in the window
//! the events a person's pointer and keyboard would, and `ui.inspect` reads its accessibility tree.
//! They act on the frames that follow, so the host answers the next request once those are drawn.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use craft_keymap::{Chord, Key as ChordKey, Platform};
use egui::accesskit::{Action, ActionRequest, Node, NodeId, TreeId, TreeUpdate};
use egui::{Context, Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput};
use notecraft_engine::{CmdError, CmdResult, ErrorCode};
use serde_json::{Value, json};

use crate::app::NotecraftApp;

/// Frames drawn after an event before what it did is told: a panel it opens asks for the focus on
/// the frame after.
const SETTLE: u8 = 2;
/// The longest text one `ui.text` types, in characters: each is typed as a key would.
pub(crate) const TEXT_MAX: usize = 1_000;
/// The characters typed in one frame.
const TYPED_AT_ONCE: usize = 50;

/// What the window shares with the channel while one listens.
#[derive(Default)]
pub(crate) struct Live {
    /// The accessibility tree of the last frame.
    tree: Option<TreeUpdate>,
    size: egui::Vec2,
    /// Events to come, one entry for each frame.
    queue: VecDeque<Vec<Event>>,
    /// Frames to draw before the events given are done, and before the tree shows what changed.
    busy: u8,
    stale: u8,
    /// The window's own context, during [`NotecraftApp`]'s turn to answer only.
    ctx: Option<Context>,
}

#[derive(Clone, Default)]
pub(crate) struct LiveHandle(Arc<Mutex<Live>>);

impl LiveHandle {
    fn lock(&self) -> MutexGuard<'_, Live> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Joins the window drawn with `ctx`, for the time of the answers.
    pub(crate) fn enter(&self, ctx: &Context) {
        if ctx.with_plugin(|_: &mut Hook| ()).is_none() {
            ctx.add_plugin(Hook(self.clone()));
        }
        ctx.enable_accesskit();
        self.lock().ctx = Some(ctx.clone());
    }

    pub(crate) fn leave(&self) {
        let mut live = self.lock();
        if let Some(ctx) = live.ctx.take()
            && (live.busy > 0 || live.stale > 0 || !live.queue.is_empty())
        {
            ctx.request_repaint();
        }
    }

    /// Whether a request must wait: for the events given before it, or, when it reads the window
    /// (`reads`), for a frame that shows what the commands before it did.
    pub(crate) fn must_wait(&self, reads: bool) -> bool {
        let live = self.lock();
        live.ctx.is_some() && (!live.queue.is_empty() || live.busy > 0 || (reads && (live.stale > 0 || live.tree.is_none())))
    }

    /// Something ran: what the last frame showed may no longer hold.
    pub(crate) fn changed(&self) {
        self.lock().stale = SETTLE;
    }
}

/// Gives the window the events, and keeps the tree it draws.
struct Hook(LiveHandle);

impl egui::Plugin for Hook {
    fn debug_name(&self) -> &'static str {
        "notecraft-control"
    }

    fn input_hook(&mut self, _: &Context, input: &mut RawInput) {
        let mut live = self.0.lock();
        if let Some(events) = live.queue.pop_front() {
            input.events.extend(events);
            live.busy = SETTLE;
        } else {
            live.busy = live.busy.saturating_sub(1);
        }
        live.stale = live.stale.saturating_sub(1);
    }

    fn output_hook(&mut self, ctx: &Context, output: &mut FullOutput) {
        let mut live = self.0.lock();
        if let Some(update) = &output.platform_output.accesskit_update {
            live.tree = Some(update.clone());
        }
        live.size = ctx.content_rect().size();
        if live.busy > 0 || live.stale > 0 || !live.queue.is_empty() {
            ctx.request_repaint();
        }
    }
}

fn refused(message: &str, reason: &str) -> CmdError {
    CmdError::new(ErrorCode::Disabled, message).with_detail("reason", reason)
}

fn role(node: &Node) -> String {
    format!("{:?}", node.role())
}

/// A node as `ui.inspect` gives it.
fn told(id: NodeId, node: &Node, focused: bool) -> Value {
    let mut entry = json!({ "id": id.0.to_string(), "role": role(node), "focused": focused });
    if let Some(map) = entry.as_object_mut() {
        for (key, text) in [("label", node.label()), ("value", node.value())] {
            if let Some(text) = text {
                map.insert(key.into(), Value::String(text.chars().take(200).collect()));
            }
        }
        if node.is_disabled() {
            map.insert("disabled".into(), json!(true));
        }
        if let Some(b) = node.bounds() {
            map.insert("bounds".into(), json!({ "x": b.x0, "y": b.y0, "width": b.x1 - b.x0, "height": b.y1 - b.y0 }));
        }
    }
    entry
}

/// The node `params` names: by `id`, or by `label` and `role` when only one has them.
fn find(tree: &TreeUpdate, params: &Value) -> Result<Option<(NodeId, Node)>, CmdError> {
    let text = |key: &str| params.get(key).and_then(Value::as_str);
    let (id, label, wanted) = (text("id"), text("label"), text("role"));
    if id.is_none() && label.is_none() && wanted.is_none() {
        return Ok(None);
    }
    let id = id.map(|id| id.parse::<u64>().map_err(|_| CmdError::invalid(Some("id"), "must be the `id` of a node of ui.inspect"))).transpose()?;
    let mut found = tree.nodes.iter().filter(|(at, node)| {
        id.is_none_or(|id| at.0 == id) && label.is_none_or(|l| node.label() == Some(l)) && wanted.is_none_or(|w| role(node).eq_ignore_ascii_case(w))
    });
    let Some(first) = found.next() else {
        return Err(CmdError::new(ErrorCode::NotFound, "the window shows no such element: see ui.inspect").with_detail("reason", "noElement"));
    };
    let more = found.count();
    if more > 0 {
        let message = format!("{} elements have this label and role: give the `id` of one", more + 1);
        return Err(CmdError::invalid(Some("id"), message).with_detail("reason", "ambiguous"));
    }
    if first.1.is_disabled() {
        return Err(refused("this element is disabled", "elementDisabled"));
    }
    Ok(Some((first.0, first.1.clone())))
}

/// Where a click reaches the element `id`: the middle of what is seen of it.
fn reach(ctx: &Context, id: NodeId) -> Result<Pos2, CmdError> {
    let not_there = || refused("this element cannot be clicked", "notClickable");
    ctx.viewport(|v| {
        let widgets = &v.prev_pass.widgets;
        let (layer, at, target) = widgets
            .layers()
            .find_map(|(layer, list)| list.iter().enumerate().find(|(_, w)| w.id.value() == id.0).map(|(at, w)| (*layer, at, *w)))
            .ok_or_else(not_there)?;
        let seen = target.interact_rect.intersect(v.input.content_rect());
        if !seen.is_positive() {
            return Err(refused("this element is out of sight: scroll to it, or give it the focus", "notVisible"));
        }
        let pos = seen.center();
        let on_it = |w: &egui::WidgetRect| w.enabled && w.sense.senses_click() && w.interact_rect.contains(pos);
        // What is drawn later is above.
        let above = widgets.get_layer(layer).skip(at + 1).any(on_it);
        let under = target.sense.senses_click() || widgets.get_layer(layer).take(at).any(on_it);
        if above {
            Err(refused("another element is over this one", "covered"))
        } else if under {
            Ok((pos, layer))
        } else {
            Err(not_there())
        }
    })
    .and_then(|(pos, layer)| {
        let modal = ctx.memory(|m| m.top_modal_layer());
        let top = ctx.layer_id_at(pos);
        if modal.is_some_and(|m| m != layer) || top.is_some_and(|t| t != layer) {
            return Err(refused("another element is over this one", "covered"));
        }
        Ok(pos)
    })
}

fn focus(id: NodeId, node: &Node) -> Result<Vec<Event>, CmdError> {
    if !node.supports_action(Action::Focus) {
        return Err(refused("this element takes no key", "notFocusable"));
    }
    Ok(vec![Event::AccessKitActionRequest(ActionRequest { action: Action::Focus, target_tree: TreeId::ROOT, target_node: id, data: None })])
}

/// The events of `chord`, as the system gives them.
fn press(chord: Chord, platform: Platform, pasted: impl FnOnce() -> Option<String>) -> Result<Vec<Event>, CmdError> {
    let m = chord.effective(platform).mods;
    let mac = platform.is_mac();
    let modifiers = Modifiers { alt: m.alt, shift: m.shift, command: m.cmd, ctrl: if mac { m.ctrl } else { m.cmd }, mac_cmd: mac && m.cmd };
    let key = chord.key.to_egui();
    let mut events = vec![Event::ModifiersChanged(modifiers)];
    let only_command = m.cmd && !m.alt && !m.shift && !m.ctrl;
    match chord.key {
        ChordKey::C if only_command => events.push(Event::Copy),
        ChordKey::X if only_command => events.push(Event::Cut),
        ChordKey::V if only_command => {
            events.push(Event::Paste(pasted().filter(|t| !t.is_empty()).ok_or_else(|| refused("the clipboard holds no text", "emptyClipboard"))?));
        }
        _ => {
            let event = |pressed| Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers };
            events.push(event(true));
            // A key that types a character does, alone or with Shift for a letter.
            let name = key.symbol_or_name();
            let letter = name.len() == 1 && name.chars().all(char::is_alphabetic);
            if !m.cmd && !m.alt && !m.ctrl {
                if chord.key == ChordKey::Space {
                    events.push(Event::Text(" ".to_owned()));
                } else if letter {
                    events.push(Event::Text(if m.shift { name.to_uppercase() } else { name.to_lowercase() }));
                } else if name.chars().count() == 1 && !m.shift && !is_arrow(chord.key) {
                    events.push(Event::Text(name.to_owned()));
                }
            }
            events.push(event(false));
        }
    }
    events.push(Event::ModifiersChanged(Modifiers::NONE));
    Ok(events)
}

fn is_arrow(key: ChordKey) -> bool {
    matches!(key, ChordKey::Up | ChordKey::Down | ChordKey::Left | ChordKey::Right)
}

impl NotecraftApp {
    /// The window's context and tree, when a channel drives a window that is drawn.
    fn live(&self) -> Result<(Context, TreeUpdate), CmdError> {
        let live = self.live.lock();
        live.ctx.clone().zip(live.tree.clone()).ok_or_else(|| refused("there is no window to act on", "noWindow"))
    }

    fn give(&self, batches: impl IntoIterator<Item = Vec<Event>>) {
        self.live.lock().queue.extend(batches);
    }

    /// The tree of the window as it is, or `None` when none is drawn.
    pub(crate) fn inspect_live(&self) -> Option<Value> {
        let live = self.live.lock();
        let tree = live.ctx.as_ref().and(live.tree.as_ref())?;
        let nodes: Vec<Value> = tree.nodes.iter().map(|(id, node)| told(*id, node, *id == tree.focus)).collect();
        Some(json!({ "width": live.size.x, "height": live.size.y, "nodes": nodes }))
    }

    /// `ui.click`.
    pub(crate) fn click_element(&mut self, params: &Value) -> CmdResult {
        let (ctx, tree) = self.live()?;
        let (id, node) = find(&tree, params)?.ok_or_else(|| CmdError::invalid(Some("id"), "name the element by `id`, or by `label` and `role`"))?;
        let pos = reach(&ctx, id)?;
        let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        self.give([vec![Event::PointerMoved(pos)], vec![button(true)], vec![button(false)], vec![Event::PointerGone]]);
        Ok(json!({ "element": told(id, &node, id == tree.focus) }))
    }

    /// `ui.key`.
    pub(crate) fn press_key(&mut self, params: &Value) -> CmdResult {
        let (ctx, tree) = self.live()?;
        let text = params.get("key").and_then(Value::as_str).unwrap_or_default();
        let chord = Chord::parse(text).map_err(|e| CmdError::invalid(Some("key"), e.to_string()))?;
        let target = find(&tree, params)?.map(|(id, node)| focus(id, &node)).transpose()?;
        let events = press(chord, craft_keymap::egui::platform(&ctx), || self.clipboard.as_mut().and_then(|c| c.text()))?;
        self.give(target.into_iter().chain([events]));
        Ok(json!({ "key": chord.portable() }))
    }

    /// `ui.text`.
    pub(crate) fn type_text(&mut self, params: &Value) -> CmdResult {
        let (_, tree) = self.live()?;
        let text = params.get("text").and_then(Value::as_str).unwrap_or_default();
        if text.is_empty() || text.chars().any(char::is_control) {
            return Err(CmdError::invalid(Some("text"), "must be text without line breaks: press Enter or Tab with ui.key"));
        }
        let target = find(&tree, params)?.map(|(id, node)| focus(id, &node)).transpose()?;
        if target.is_none() && tree.nodes.iter().find(|(id, _)| *id == tree.focus).is_none_or(|(_, n)| !n.supports_action(Action::Focus)) {
            return Err(refused("nothing has the focus: name the element to type in", "noFocus"));
        }
        let typed: Vec<char> = text.chars().collect();
        let batches: Vec<Vec<Event>> = typed.chunks(TYPED_AT_ONCE).map(|c| c.iter().map(|c| Event::Text(c.to_string())).collect()).collect();
        self.give(target.into_iter().chain(batches));
        Ok(json!({ "typed": typed.len() }))
    }

    /// Adds to the engine's `workspace.inspect` what the window shows.
    pub(crate) fn add_window_state(&self, state: &mut Value) {
        let Some(map) = state.as_object_mut().filter(|m| m.get("open") == Some(&json!(true))) else { return };
        map.insert("page".into(), json!(self.page.as_ref().map(|p| json!({ "page": p.id, "title": p.title }))));
        map.insert("sourceMode".into(), json!(self.source.is_some()));
        map.insert("unsaved".into(), json!(self.source_dirty()));
        map.insert("status".into(), json!(self.status));
    }
}
