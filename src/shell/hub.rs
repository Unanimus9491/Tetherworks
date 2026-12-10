//! The hub: a tile per tool (live stats on built tools, "Coming soon" on planned ones), the EVE
//! characters every tool shares, and buttons for websites, all on a grid of cells in sections
//! you arrange: drag to place, drop on another to swap, drag the corner to resize, right-click
//! for sizes and section options. The layout logic is in hub_grid.rs (plan: claude/hub-grid.md).

use super::hub_grid::{self as grid, Band, Columns, DropKind, Grid, Kind, Layout, Placed};
use serde::{Deserialize, Serialize};
use tetherworks_core::esi;
use tetherworks_core::gamedata as data;
use tetherworks_core::icons::{Icons, origin};
use tetherworks_core::shared::Shared;
use tetherworks_core::theme::*;
use tetherworks_core::widgets::*;
use tetherworks_core::tool::{Feature, Icon, Stage, Summary, Tone, Tool, dev_only, stage, usable};
use eframe::egui::{self, Align2, Color32, CursorIcon, Pos2, Rect, Sense, Stroke, TextureHandle, Ui, Vec2, pos2, vec2};

/// Tools that aren't built yet, shown on the hub as "Coming soon".
pub struct Planned {
    /// The id the real tool will have, so its tile keeps its place on the hub.
    pub id: &'static str,
    pub name: &'static str,
    pub tagline: &'static str,
    pub blurb: [&'static str; 2],
    pub icon: Icon,
}

pub const PLANNED: [Planned; 2] = [
    Planned {
        id: "market",
        name: "NPC Market",
        tagline: "Everything NPCs sell, in every region",
        blurb: ["Browse NPC-sold items and blueprints across all regions.", "Live NPC prices, sellers and the nearest station."],
        icon: Icon::Market,
    },
    Planned {
        id: "vault",
        name: "Hoarder's Vault",
        tagline: "Revel in riches",
        blurb: ["See your stockpiled ore and what its minerals are worth.", "Count the ships your blueprints can build from it."],
        icon: Icon::Vault,
    },
];

const ICON: f32 = 46.0;
/// The resize grip in an item's bottom-right corner.
const GRIP: f32 = 18.0;

/// Draws the hub. Returns the index of a tool to open, if one was clicked.
pub fn show(ui: &mut Ui, sh: &mut Shared, tools: &[Box<dyn Tool>], state: &mut HubState) -> Option<usize> {
    state.icons.poll(ui.ctx());
    let mut open = None;
    egui::CentralPanel::default_margins()
        .frame(egui::Frame::new().fill(GROUND).inner_margin(egui::Margin { left: 16, right: 16, top: 6, bottom: 0 }))
        .show(ui, |ui| {
            sh.rename_notice(ui);
            sh.update_banner(ui);
            donate_note(ui);
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 16, bottom: 24 }).show(ui, |ui| {
                    header(ui);
                    open = board(ui, sh, tools, state);
                });
            });
        });
    link_dialog(ui.ctx(), sh, state);
    open
}

/// A small line pinned to the bottom of the hub, asking for ISK donations.
fn donate_note(ui: &mut Ui) {
    egui::Panel::bottom("hub_donate").resizable(false).show_separator_line(false).frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 10))).show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.horizontal(|ui| {
                let f = font(11.5);
                let parts = [("If you find Tetherworks helpful, consider donating ISK to ", MUTED), ("Unanimus", GOLD_PALE), (" in game. o7", MUTED)];
                let w: f32 = parts.iter().map(|(t, c)| ui.painter().layout_no_wrap(t.to_string(), f.clone(), *c).size().x).sum();
                ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                ui.spacing_mut().item_spacing.x = 0.0;
                for (t, c) in parts {
                    ui.label(egui::RichText::new(t).font(f.clone()).color(c));
                }
            });
        });
    });
}

fn header(ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(data::APP_NAME).font(font_bold(26.0)));
        ui.add_space(10.0);
        ui.label(egui::RichText::new(data::APP_TAGLINE).color(MUTED));
    });
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    paint_divider(ui.painter(), r.left(), r.right(), r.top() + 13.0);
}

// ------------------------------------------------------------------ the grid
/// What a grid item shows.
#[derive(Clone, Copy, PartialEq)]
enum Thing {
    Tool(usize),
    Planned(usize),
    Char(usize),
    Link(usize),
    AddChar,
    AddLink,
}

/// Everything on the hub, in hub order, with its grid id.
fn things(sh: &Shared, tools: &[Box<dyn Tool>], links: &[Link]) -> Vec<(String, Kind, Thing)> {
    let mut v: Vec<(String, Kind, Thing)> = tools.iter().enumerate().map(|(i, t)| (format!("tool:{}", t.id()), Kind::Tool, Thing::Tool(i))).collect();
    v.extend(PLANNED.iter().enumerate().map(|(j, p)| (format!("tool:{}", p.id), Kind::Tool, Thing::Planned(j))));
    v.extend(sh.accounts.iter().enumerate().map(|(a, acc)| (format!("char:{}", acc.character_id), Kind::Character, Thing::Char(a))));
    v.push((grid::ADD_CHAR.into(), Kind::Add, Thing::AddChar));
    v.extend(links.iter().enumerate().map(|(k, l)| (format!("link:{}", l.id), Kind::Link, Thing::Link(k))));
    v.push((grid::ADD_LINK.into(), Kind::Add, Thing::AddLink));
    v
}

/// Something clicked or chosen this frame, carried out once the grid is drawn.
enum Act {
    OpenTool(usize),
    Login,
    OpenUrl(String),
    AddLink,
    EditLink(usize),
    RemoveLink(usize),
    Resize(usize, String, u16, u16),
    AddSection(usize),
    RemoveSection(usize),
    MoveSection(usize, bool),
    Lock(bool),
    Save,
}

/// An item being dragged to a new place, or resized by its corner.
#[derive(Clone)]
struct GridDrag {
    id: String,
    kind: Kind,
    /// Its section.
    from: usize,
    /// Pointer minus the item's top-left, when picked up.
    grab: Vec2,
    resize: bool,
    start: Pos2,
    size: (u16, u16),
    /// The item's drawn size, for the copy that follows the pointer.
    rect_size: Vec2,
}

/// What every item needs to draw itself.
struct Ctx<'a> {
    sh: &'a Shared,
    tools: &'a [Box<dyn Tool>],
    last: Option<String>,
    synced: String,
}

fn board(ui: &mut Ui, sh: &mut Shared, tools: &[Box<dyn Tool>], st: &mut HubState) -> Option<usize> {
    let things = things(sh, tools, &st.links);
    let ids: Vec<(String, Kind)> = things.iter().map(|(i, k, _)| (i.clone(), *k)).collect();
    let mut dirty = st.layout.sync(&ids);
    let avail = ui.available_width();
    let dragging = st.drag.is_some();
    let g = st.layout.grid(avail, dragging);
    st.shown_cols = st.layout.grid(avail, false).cols;
    let (bands, placed) = st.layout.arrange(&ids, g.cols, dragging);
    dirty |= placed;
    let locked = st.layout.locked;
    let thing_of = |id: &str| things.iter().find(|t| t.0 == id).map(|t| t.2);
    let cx = Ctx { sh, tools, last: sh.settings.get("last_tool"), synced: synced_text(sh) };
    let mut acts: Vec<Act> = Vec::new();
    let mut boards: Vec<Rect> = Vec::new();
    let moving = st.drag.as_ref().filter(|d| !d.resize).map(|d| d.id.clone());

    for (i, band) in bands.iter().enumerate() {
        if i > 0 {
            ui.add_space(22.0);
        }
        // characters in this section that need logging in again
        let states: Vec<CharState> = band
            .placed
            .iter()
            .filter_map(|p| match thing_of(&p.id) {
                Some(Thing::Char(a)) => cx.sh.accounts.get(a).map(char_state),
                _ => None,
            })
            .collect();
        section_header(ui, &mut st.layout, i, band, &states, g.ox, st.shown_cols, &mut acts);
        ui.add_space(6.0);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), Grid::band_height(band.rows)), Sense::hover());
        boards.push(rect);
        if st.drag.is_some() {
            // the cells, while something is being placed
            for r in 0..band.rows {
                for c in 0..g.cols {
                    ui.painter().rect_stroke(g.rect(rect.min, c, r, 1, 1), 0.0, Stroke::new(1.0, pale_gold_a(22)), egui::StrokeKind::Inside);
                }
            }
        }
        if band.placed.is_empty() && !locked {
            let c = pos2(rect.left() + g.ox + g.width() / 2.0, rect.center().y);
            ui.painter().text(c, Align2::CENTER_CENTER, "Empty section: drag anything here", font(12.0), MUTED);
        }
        for p in &band.placed {
            if let Some(thing) = thing_of(&p.id) {
                let r = g.rect(rect.min, p.c, p.r, p.w, p.h);
                item(ui, &cx, st, &bands, g, i, p, r, thing, moving.as_deref() == Some(p.id.as_str()), &mut acts);
            }
        }
    }
    if !locked {
        ui.add_space(20.0);
        ui.horizontal(|ui| {
            ui.add_space(g.ox);
            if add_chip_w(ui, "+ Add section", 150.0, 32.0).on_hover_text("A new section below the last one. Right-click a section's name for its options.").clicked() {
                acts.push(Act::AddSection(bands.len().saturating_sub(1)));
            }
        });
    }

    // dragging: follow the pointer, show where it lands, drop on release
    if let Some(d) = st.drag.clone() {
        let ptr = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()));
        let down = ui.input(|i| i.pointer.any_down());
        if let Some(ptr) = ptr {
            if d.resize {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeNwSe);
                let (dw, dh) = g.cells(ptr.x - d.start.x, ptr.y - d.start.y);
                let want = (d.size.0 as i32 + dw, d.size.1 as i32 + dh);
                let now = st.layout.items.get(&d.id).map(|s| (s.w, s.h));
                if let Some((w, h)) = st.layout.nearest_size(&bands, g.cols, d.from, &d.id, d.kind, want)
                    && now != Some((w, h))
                {
                    st.layout.resize(&bands, d.from, &d.id, w, h);
                    dirty = true;
                }
            } else if let Some(to) = band_under(&boards, ptr) {
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                let top_left = ptr - d.grab;
                let (c, r) = g.snap(boards[to].min, top_left);
                if let Some(plan) = st.layout.plan(&bands, g.cols, &d.id, d.from, to, c, r) {
                    let fg = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("hub_drag")));
                    let color = match plan.kind {
                        DropKind::Move => GOLD,
                        DropKind::Swap(_) => GOLD_PALE,
                        DropKind::Blocked => MISSING_WARN,
                    };
                    let land = g.rect(boards[to].min, plan.c, plan.r, plan.w, plan.h).expand(4.0);
                    shape_stroke(ui.painter(), land, 10.0, CUT, Stroke::new(2.0, color));
                    if let DropKind::Swap(other) = &plan.kind
                        && let (Some(q), Some(o)) = (bands[d.from].get(&d.id), bands[to].get(other))
                    {
                        // where the other item goes: the dragged one's old place
                        let back = g.rect(boards[d.from].min, q.c, q.r, o.w, o.h).expand(4.0);
                        shape_stroke(ui.painter(), back, 10.0, CUT, Stroke::new(1.5, pale_gold_a(150)));
                    }
                    // the item itself, under the pointer
                    if let Some(thing) = thing_of(&d.id) {
                        let r = Rect::from_min_size(top_left, d.rect_size);
                        fg.rect_filled(r.translate(vec2(0.0, 10.0)).expand(2.0), 12.0, Color32::from_black_alpha(90));
                        let (w, h) = st.layout.items.get(&d.id).map(|s| (s.w.min(g.cols), s.h)).unwrap_or(d.size);
                        paint_thing(ui, &fg, &cx, st, thing, r, w, h, true, ui.scope_id().with(("hub_ghost", &d.id)));
                    }
                    if !down && st.layout.apply(&bands, &d.id, d.from, &plan) {
                        dirty = true;
                    }
                }
            }
        }
        if !down {
            st.drag = None;
        }
    }

    let mut open = None;
    for a in acts {
        match a {
            Act::OpenTool(i) => open = Some(i),
            Act::Login => sh.start_login(),
            Act::OpenUrl(url) => ui.ctx().open_url(egui::OpenUrl::new_tab(url)),
            Act::AddLink => st.dialog = Some(LinkDialog { editing: None, title: String::new(), url: String::new(), gold: true, focus: true }),
            Act::EditLink(k) => {
                if let Some(l) = st.links.get(k) {
                    st.dialog = Some(LinkDialog { editing: Some(k), title: l.title.clone(), url: l.url.clone(), gold: l.gold, focus: true });
                }
            }
            Act::RemoveLink(k) => {
                if k < st.links.len() {
                    st.links.remove(k);
                    st.save_links(sh);
                }
            }
            Act::Resize(b, id, w, h) => {
                st.layout.resize(&bands, b, &id, w, h);
                dirty = true;
            }
            Act::AddSection(i) => {
                st.layout.add_section(i);
                dirty = true;
            }
            Act::RemoveSection(i) => {
                st.layout.remove_section(i);
                dirty = true;
            }
            Act::MoveSection(i, up) => {
                st.layout.move_section(i, up);
                dirty = true;
            }
            Act::Lock(on) => {
                st.layout.locked = on;
                dirty = true;
            }
            Act::Save => dirty = true,
        }
    }
    if dirty {
        st.save_layout(sh);
    }
    open
}

/// The section under the pointer: the board it's over, or the nearest one above or below.
fn band_under(boards: &[Rect], p: Pos2) -> Option<usize> {
    let dist = |r: &Rect| if p.y < r.top() { r.top() - p.y } else { (p.y - r.bottom()).max(0.0) };
    boards.iter().enumerate().min_by(|a, b| dist(a.1).total_cmp(&dist(b.1))).map(|(i, _)| i)
}

/// A section's name over its band, with a ⋯ for its options (also on right-click).
#[allow(clippy::too_many_arguments)]
fn section_header(ui: &mut Ui, layout: &mut Layout, i: usize, band: &Band, chars: &[CharState], ox: f32, cols: u16, acts: &mut Vec<Act>) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click());
    let p = ui.painter();
    let sec = &layout.sections[i];
    let name = if sec.name.trim().is_empty() { "UNTITLED".to_string() } else { sec.name.to_uppercase() };
    let mut x = p.text(pos2(rect.left() + ox, rect.center().y), Align2::LEFT_CENTER, name, font_bold(11.0), MUTED).right();
    let mut part = |text: String, color: Color32, bold: bool| {
        let f = if bold { font_bold(11.0) } else { font(11.0) };
        x = p.text(pos2(x, rect.center().y), Align2::LEFT_CENTER, text, f, color).right();
    };
    let n = chars.iter().filter(|s| **s != CharState::Ok).count();
    if n > 0 {
        let color = if chars.contains(&CharState::Lapsed) { MISSING_WARN } else { GOLD_PALE };
        part(format!(" \u{b7} {n} {} logging in again", if n == 1 { "needs" } else { "need" }), color, true);
    }
    if let Some(rows) = sec.rows {
        part(format!(" \u{b7} {rows} row{}", if rows == 1 { "" } else { "s" }), MUTED, false);
    }
    if band.over {
        part(format!(" \u{b7} needs {} to fit", band.used), GOLD_PALE, false);
    }
    let dots = Rect::from_min_size(pos2(x + 8.0, rect.center().y - 10.0), vec2(26.0, 20.0));
    let d = ui.interact(dots, ui.scope_id().with(("hub_section_more", i)), Sense::click());
    if resp.hovered() || d.hovered() {
        let c = if d.hovered() { TEXT } else { MUTED };
        if d.hovered() {
            shape_stroke(ui.painter(), dots, 4.0, 4.0, Stroke::new(1.0, BORDER));
        }
        ui.painter().text(dots.center(), Align2::CENTER_CENTER, "\u{22ef}", font_bold(13.0), c);
    }
    let d = d.on_hover_text("Section options").on_hover_cursor(CursorIcon::PointingHand);
    // it has a name box and steppers, so clicks inside mustn't close it (its commands close it)
    let stay = egui::PopupCloseBehavior::CloseOnClickOutside;
    egui::Popup::menu(&d).close_behavior(stay).show(|ui| section_menu(ui, layout, i, band, cols, acts));
    egui::Popup::context_menu(&resp).close_behavior(stay).show(|ui| section_menu(ui, layout, i, band, cols, acts));
}

fn section_menu(ui: &mut Ui, layout: &mut Layout, i: usize, band: &Band, cols: u16, acts: &mut Vec<Act>) {
    ui.set_min_width(250.0);
    let small = |t: &str| egui::RichText::new(t).font(font(12.0)).color(MUTED);
    if layout.locked {
        let mut on = true;
        if ui.checkbox(&mut on, "Lock layout").on_hover_text("Untick to move, resize and edit sections again").changed() {
            acts.push(Act::Lock(on));
            ui.close();
        }
        return;
    }
    ui.horizontal(|ui| {
        ui.label(small("Name"));
        if ui.add(egui::TextEdit::singleline(&mut layout.sections[i].name).desired_width(180.0)).changed() {
            acts.push(Act::Save);
        }
    });
    ui.horizontal(|ui| {
        ui.label(small("Rows"));
        let rows = layout.sections[i].rows;
        let shown = rows.unwrap_or(band.used.max(1)) as i32;
        if let Some(n) = stepper(ui, shown, 1, 30, 1, true) {
            layout.sections[i].rows = Some(n as u16);
            acts.push(Act::Save);
        }
        if ui.add(egui::Button::new("Auto").selected(rows.is_none())).on_hover_text("Fit what's in it").clicked() {
            layout.sections[i].rows = None;
            acts.push(Act::Save);
        }
    });
    let hint = match layout.sections[i].rows {
        Some(n) => format!("Fixed at {n}; its items need {}.", band.used),
        None => "Auto: fits what's in it (a spare row appears while you drag).".to_string(),
    };
    ui.label(small(&hint));
    ui.horizontal(|ui| {
        ui.label(small("Hub columns"));
        if columns_picker(ui, &mut layout.columns, cols) {
            acts.push(Act::Save);
        }
    });
    ui.label(small(columns_hint(layout.columns)));
    ui.separator();
    let last = layout.sections.len() - 1;
    if ui.add_enabled(i > 0, egui::Button::new("Move section up")).clicked() {
        acts.push(Act::MoveSection(i, true));
        ui.close();
    }
    if ui.add_enabled(i < last, egui::Button::new("Move section down")).clicked() {
        acts.push(Act::MoveSection(i, false));
        ui.close();
    }
    if ui.button("Add section below").clicked() {
        acts.push(Act::AddSection(i));
        ui.close();
    }
    ui.separator();
    let label = match layout.removal_target(i) {
        Some(to) if !band.placed.is_empty() => format!("Remove section (its items move to {to})"),
        _ => "Remove section".to_string(),
    };
    if ui.add_enabled(last > 0, egui::Button::new(egui::RichText::new(label).color(MISSING_WARN))).clicked() {
        acts.push(Act::RemoveSection(i));
        ui.close();
    }
    ui.separator();
    let mut on = false;
    if ui.checkbox(&mut on, "Lock layout").on_hover_text("Items only click: no dragging, resizing or section editing").changed() {
        acts.push(Act::Lock(on));
        ui.close();
    }
}

/// Auto / Fit / a number of columns, for the whole hub. `shown` is how many there are now, for
/// the number box while it's on Auto or Fit. Returns true if it changed.
pub fn columns_picker(ui: &mut Ui, columns: &mut Columns, shown: u16) -> bool {
    let mut changed = false;
    if ui.add(egui::Button::new("Auto").selected(*columns == Columns::Auto)).on_hover_text(columns_hint(Columns::Auto)).clicked() {
        *columns = Columns::Auto;
        changed = true;
    }
    if ui.add(egui::Button::new("Fit").selected(*columns == Columns::Fit)).on_hover_text(columns_hint(Columns::Fit)).clicked() {
        *columns = Columns::Fit;
        changed = true;
    }
    let n = match *columns {
        Columns::Fixed(n) => n,
        _ => shown,
    };
    if let Some(v) = stepper(ui, n as i32, 1, 40, 1, true) {
        *columns = Columns::Fixed(v as u16);
        changed = true;
    }
    changed
}

pub fn columns_hint(columns: Columns) -> &'static str {
    match columns {
        Columns::Auto => "Auto: as many columns as fit, stretched to fill the window.",
        Columns::Fit => "Fit: just enough columns for what's placed, centred.",
        Columns::Fixed(_) => "A set number of columns, centred (fewer if the window is narrow).",
    }
}

/// One grid item: drawn, clicked, dragged, resized by its corner, right-clicked for its size.
#[allow(clippy::too_many_arguments)]
fn item(ui: &mut Ui, cx: &Ctx, st: &mut HubState, bands: &[Band], g: Grid, b: usize, p: &Placed, rect: Rect, thing: Thing, moving: bool, acts: &mut Vec<Act>) {
    let locked = st.layout.locked;
    let id = ui.scope_id().with(("hub_item", &p.id));
    let resp = ui.interact(rect, id, if locked { Sense::click() } else { Sense::click_and_drag() });
    let idle = st.drag.is_none();
    let hovered = resp.hovered() && idle;
    if moving {
        // its place while it's being moved
        shape_stroke(ui.painter(), rect, 10.0, CUT, Stroke::new(1.0, pale_gold_a(70)));
    } else {
        paint_thing(ui, ui.painter(), cx, st, thing, rect, p.w, p.h, hovered, id);
    }
    let clickable = match thing {
        Thing::Tool(i) => usable(cx.tools[i].as_ref(), cx.sh),
        Thing::Planned(_) => false,
        Thing::Char(a) => cx.sh.accounts.get(a).is_some_and(|acc| char_state(acc) != CharState::Ok),
        _ => true,
    };
    if !locked {
        let grip = Rect::from_min_size(rect.max - Vec2::splat(GRIP), Vec2::splat(GRIP));
        let h = ui.interact(grip, id.with("grip"), Sense::drag());
        let resizing = st.drag.as_ref().is_some_and(|d| d.resize && d.id == p.id);
        if (idle && (resp.contains_pointer() || h.hovered())) || resizing {
            let (a, c) = (grip.max - vec2(5.0, 12.0), grip.max - vec2(5.0, 5.0));
            let s = Stroke::new(2.0, if h.hovered() || resizing { GOLD } else { pale_gold_a(140) });
            ui.painter().line_segment([a, c], s);
            ui.painter().line_segment([c, grip.max - vec2(12.0, 5.0)], s);
        }
        let h = h.on_hover_cursor(CursorIcon::ResizeNwSe);
        if h.drag_started()
            && idle
            && let Some(ptr) = h.interact_pointer_pos()
        {
            let size = st.layout.items.get(&p.id).map(|s| (s.w, s.h)).unwrap_or((p.w, p.h));
            st.drag = Some(GridDrag { id: p.id.clone(), kind: p.kind, from: b, grab: ptr - rect.min, resize: true, start: ptr, size, rect_size: rect.size() });
        }
        if resp.drag_started()
            && st.drag.is_none()
            && let Some(ptr) = resp.interact_pointer_pos()
        {
            st.drag = Some(GridDrag { id: p.id.clone(), kind: p.kind, from: b, grab: ptr - rect.min, resize: false, start: ptr, size: (p.w, p.h), rect_size: rect.size() });
        }
    }
    if resp.clicked() {
        match thing {
            Thing::Tool(i) if clickable => acts.push(Act::OpenTool(i)),
            Thing::Char(_) if clickable => acts.push(Act::Login),
            Thing::Link(k) => acts.push(Act::OpenUrl(st.links[k].url.clone())),
            Thing::AddChar => acts.push(Act::Login),
            Thing::AddLink => acts.push(Act::AddLink),
            _ => {}
        }
    }
    // right-click: its size (and a link's Edit / Remove)
    let is_link = matches!(thing, Thing::Link(_));
    if !locked || is_link {
        resp.context_menu(|ui| {
            if !locked {
                ui.label(egui::RichText::new("Size").font(font(12.0)).color(MUTED));
                ui.horizontal(|ui| {
                    let now = st.layout.items.get(&p.id).map(|s| (s.w, s.h));
                    for &(w, h) in p.kind.sizes() {
                        let on = now == Some((w, h));
                        let can = on || st.layout.can_resize(bands, g.cols, b, &p.id, p.kind, w, h);
                        let r = ui.add_enabled(can, egui::Button::new(format!("{w}\u{d7}{h}")).selected(on));
                        let r = if can { r } else { r.on_disabled_hover_text("Something is in the way") };
                        if r.clicked() {
                            acts.push(Act::Resize(b, p.id.clone(), w, h));
                            ui.close();
                        }
                    }
                });
            }
            if let Thing::Link(k) = thing {
                if !locked {
                    ui.separator();
                }
                if ui.button("Edit\u{2026}").clicked() {
                    acts.push(Act::EditLink(k));
                    ui.close();
                }
                if ui.button(egui::RichText::new("Remove").color(MISSING_WARN)).clicked() {
                    acts.push(Act::RemoveLink(k));
                    ui.close();
                }
            }
        });
    }
    if !idle {
        return;
    }
    let resp = if clickable { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp };
    let small = p.w == 1;
    match thing {
        Thing::Tool(i) if small => {
            let t = &cx.tools[i];
            resp.on_hover_text(format!("{}\n{}", t.name(), t.tagline()));
        }
        Thing::Planned(j) if small => {
            resp.on_hover_text(format!("{}: coming soon\n{}", PLANNED[j].name, PLANNED[j].tagline));
        }
        Thing::Char(a) => {
            if let Some(acc) = cx.sh.accounts.get(a) {
                resp.on_hover_ui(|ui| char_tooltip(ui, acc, char_state(acc), &cx.synced));
            }
        }
        Thing::Link(k) => {
            let l = &st.links[k];
            resp.on_hover_text(if small { format!("{}\n{}", l.title, l.url) } else { l.url.clone() });
        }
        Thing::AddChar => {
            resp.on_hover_text(if cx.sh.accounts.is_empty() {
                "Log in with EVE to fill in your blueprints from your characters."
            } else {
                "Log in another character with EVE. Characters are shared by all tools."
            });
        }
        Thing::AddLink => {
            resp.on_hover_text("A button for a website you use, like Janice");
        }
        _ => {}
    }
}

/// Draws item `thing` in `rect` (w×h cells) with painter `p`.
#[allow(clippy::too_many_arguments)]
fn paint_thing(ui: &Ui, p: &egui::Painter, cx: &Ctx, st: &mut HubState, thing: Thing, rect: Rect, w: u16, h: u16, hovered: bool, id: egui::Id) {
    match thing {
        Thing::Tool(i) => {
            let tool = cx.tools[i].as_ref();
            if !usable(tool, cx.sh) {
                // in development: everyone else sees it coming
                let blurb = ["Being built right now.", "It opens here in a future update."];
                planned_tile(p, rect, w, h, tool.name(), tool.tagline(), &blurb, tool.icon());
                return;
            }
            // the developer opens tools still in development (DEV); Beta tools are open to everyone (BETA)
            let chip = if dev_only(tool, cx.sh) {
                Some("DEV")
            } else if stage(tool, cx.sh) == Stage::Beta {
                Some("BETA")
            } else {
                None
            };
            let is_last = cx.last.as_deref() == Some(tool.id());
            live_tile(p, rect, w, h, tool.name(), tool.tagline(), tool.icon(), &tool.summary(cx.sh), is_last, hovered, chip);
        }
        Thing::Planned(j) => {
            let pl = &PLANNED[j];
            planned_tile(p, rect, w, h, pl.name, pl.tagline, &pl.blurb, pl.icon);
        }
        Thing::Char(a) => {
            if let Some(acc) = cx.sh.accounts.get(a) {
                let state = char_state(acc);
                let status = match state {
                    CharState::Lapsed => "Log in again",
                    CharState::Outdated => "Outdated scope",
                    CharState::Ok => &cx.synced,
                };
                char_tile(ui, p, rect, w, h, acc, state, status, hovered, id, st.test);
            }
        }
        Thing::Link(k) => {
            let link = st.links[k].clone();
            let icon = if st.test { None } else { st.icons.site(&link.url, link.gold).cloned() };
            link_tile(ui, p, rect, w, &link, icon.as_ref(), hovered, id, st.test);
        }
        Thing::AddChar => {
            let label = if cx.sh.accounts.is_empty() { "+ Log in with EVE" } else { "+ Add character" };
            add_tile(p, rect, w, label, hovered);
        }
        Thing::AddLink => add_tile(p, rect, w, "+ Add link", hovered),
    }
}

// ------------------------------------------------------------------ tool tiles
/// Icon, name and tagline across the top of `rect`. Returns the y below them.
fn tile_head(p: &egui::Painter, rect: Rect, name: &str, tagline: &str, icon: Icon, dim: f32, chip: Option<&str>) -> f32 {
    let fade = |c: Color32| c.gamma_multiply(dim);
    let icon_r = Rect::from_min_size(rect.min + vec2(16.0, 16.0), Vec2::splat(ICON));
    paint_icon(p, icon_r, icon, dim);
    let tx = icon_r.right() + 14.0;
    let wrap = rect.right() - 14.0 - tx;
    let name_g = p.layout(name.to_string(), font_bold(17.0), fade(TEXT), wrap);
    let tag_g = p.layout(tagline.to_string(), font(12.0), fade(MUTED), wrap);
    let block_h = name_g.size().y + 3.0 + tag_g.size().y;
    let top = (icon_r.center().y - block_h / 2.0).max(rect.top() + 12.0);
    let name_h = name_g.size().y;
    let name_w = name_g.size().x;
    p.galley(pos2(tx, top), name_g, TEXT);
    if let Some(chip) = chip {
        // BETA / DEV beside the name
        let g = p.layout_no_wrap(chip.to_string(), font_bold(10.0), GROUND);
        let r = Rect::from_min_size(pos2(tx + name_w.min(wrap - g.size().x - 14.0) + 8.0, top + name_h / 2.0 - 9.0), vec2(g.size().x + 12.0, 18.0));
        shape_fill(p, r, 4.0, 4.0, if chip == "BETA" { GOLD } else { MUTED });
        p.galley(r.center() - g.size() / 2.0, g, GROUND);
    }
    let tag_bottom = top + name_h + 3.0 + tag_g.size().y;
    p.galley(pos2(tx, top + name_h + 3.0), tag_g, MUTED);
    tag_bottom.max(icon_r.bottom())
}

/// The part of a one-row tile its head sits in, centred top to bottom.
fn head_rect(rect: Rect) -> Rect {
    Rect::from_min_size(pos2(rect.left(), rect.center().y - ICON / 2.0 - 16.0), vec2(rect.width(), ICON + 32.0))
}

/// A one-cell-wide tile: the icon, then the name under it (if it's tall enough). Returns the y
/// below them.
fn narrow_head(p: &egui::Painter, rect: Rect, h: u16, name: &str, icon: Icon, dim: f32, chip: Option<&str>) -> f32 {
    let size = if h == 1 { (rect.height() - 28.0).clamp(24.0, 56.0) } else { ICON };
    let top = if h == 1 { rect.center().y - size / 2.0 } else { rect.top() + 22.0 };
    paint_icon(p, Rect::from_center_size(pos2(rect.center().x, top + size / 2.0), Vec2::splat(size)), icon, dim);
    let mut bottom = top + size;
    if h > 1 {
        // the name centred, line by line when it wraps
        let mut job = egui::text::LayoutJob::simple(name.to_string(), font_bold(14.0), TEXT.gamma_multiply(dim), rect.width() - 20.0);
        job.halign = egui::Align::Center;
        let g = p.layout_job(job);
        bottom = top + size + 12.0 + g.size().y;
        p.galley(pos2(rect.center().x, top + size + 12.0), g, TEXT);
    }
    narrow_chip(p, rect, chip);
    bottom
}

/// BETA / DEV in the top-right corner of a one-wide tile.
fn narrow_chip(p: &egui::Painter, rect: Rect, chip: Option<&str>) {
    if let Some(chip) = chip {
        let g = p.layout_no_wrap(chip.to_string(), font_bold(9.0), GROUND);
        let r = Rect::from_min_size(pos2(rect.right() - g.size().x - 18.0, rect.top() + 8.0), vec2(g.size().x + 10.0, 15.0));
        shape_fill(p, r, 4.0, 4.0, if chip == "BETA" { GOLD } else { MUTED });
        p.galley(r.center() - g.size() / 2.0, g, GROUND);
    }
}

fn tile_footer_line(p: &egui::Painter, rect: Rect) -> f32 {
    let y = rect.bottom() - 40.0;
    p.rect_filled(Rect::from_min_size(pos2(rect.left() + 16.0, y), vec2(rect.width() - 32.0, 1.0)), 0, Color32::from_white_alpha(18));
    rect.bottom() - 20.0
}

fn line_font(tone: &Tone) -> (egui::FontId, Color32) {
    match tone {
        Tone::Muted => (font(12.5), MUTED),
        Tone::Bold => (font_bold(12.5), TEXT),
        Tone::Gold => (font(12.5), GOLD),
        Tone::Pale => (font_bold(12.5), GOLD_PALE),
    }
}

/// How wide a stat line is drawn.
fn line_width(p: &egui::Painter, line: &[(String, Tone)]) -> f32 {
    line.iter().map(|(t, tone)| p.layout_no_wrap(t.clone(), line_font(tone).0, TEXT).size().x).sum()
}

fn paint_line(p: &egui::Painter, at: Pos2, line: &[(String, Tone)]) {
    let mut x = at.x;
    for (text, tone) in line {
        let (f, c) = line_font(tone);
        x = p.text(pos2(x, at.y), Align2::LEFT_CENTER, text, f, c).right();
    }
}

#[allow(clippy::too_many_arguments)]
fn live_tile(p: &egui::Painter, rect: Rect, w: u16, h: u16, name: &str, tagline: &str, icon: Icon, s: &Summary, is_last: bool, hovered: bool, chip: Option<&str>) {
    shape_fill(p, rect, 10.0, CUT, CHARCOAL);
    let clip = p.with_clip_rect(rect.intersect(p.clip_rect()));
    if w == 1 && h >= 2
        && let Some(feature) = &s.feature
    {
        // one wide and tall: icon and name on top, the tool's picture below
        let top = narrow_head(&clip, rect, h, name, icon, 1.0, chip) + 8.0;
        let area = Rect::from_min_max(pos2(rect.left() + 10.0, top), pos2(rect.right() - 10.0, rect.bottom() - 12.0));
        narrow_feature(&clip, area, feature, narrow_dial_r(rect));
    } else if w == 1 && h >= 2 && s.dial.is_some() {
        // one wide and tall: icon and name on top, a modest dial centred in the space below
        let (outer, inner) = s.dial.unwrap_or_default();
        let top = narrow_head(&clip, rect, h, name, icon, 1.0, chip) + 8.0;
        let area = Rect::from_min_max(pos2(rect.left(), top), pos2(rect.right(), rect.bottom() - 12.0));
        // the outer ring's half-width is a tenth of the radius
        paint_dial_r(&clip, area.center(), narrow_dial_r(rect), outer, inner, outer >= 1.0);
    } else if w == 1 && h >= 2 {
        // one wide and tall, no dial: icon and name on top, the headline figures below
        let top = narrow_head(&clip, rect, h, name, icon, 1.0, chip) + 8.0;
        let area = Rect::from_min_max(pos2(rect.left() + 10.0, top), pos2(rect.right() - 10.0, rect.bottom() - 12.0));
        narrow_figures(&clip, area, &s.lines);
    } else if w == 1 {
        narrow_head(&clip, rect, h, name, icon, 1.0, chip);
    } else if h == 1 {
        tile_head(&clip, head_rect(rect), name, tagline, icon, 1.0, chip);
    } else {
        let head_bottom = tile_head(&clip, rect, name, tagline, icon, 1.0, chip);
        let body_top = head_bottom + 18.0;
        let fy = tile_footer_line(&clip, rect);
        let r = dial_radius(rect, h, body_top);
        let big = r > DIAL_R;
        // half the outer ring's width, which sits outside `r`'s line
        let ring = 3.0 * r / DIAL_R;
        // as many lines as fit above the footer; wide tiles take a second column
        let line_h = 21.0;
        let room = ((fy - 28.0 - body_top) / line_h).floor().max(1.0) as usize;
        let two = !big && w >= 3 && s.lines.len() > room;
        let shown = s.lines.len().min(if two { room * 2 } else { room });
        let rows = if two { shown.div_ceil(2) } else { shown };
        let mut tx = rect.left() + 16.0;
        let mut cy = body_top + r + 3.0;
        if let Some((outer, inner)) = s.dial {
            let mut cx = rect.left() + 16.0 + r + 3.0;
            if big {
                // a big dial and its lines sit centred in the space between head and footer
                let lines_w = s.lines.iter().take(shown).map(|l| line_width(&clip, l)).fold(0.0, f32::max);
                let group = 2.0 * (r + 3.0) + ring + 18.0 + lines_w;
                let left = rect.left() + ((rect.width() - group) / 2.0).max(16.0);
                cx = left + r + 3.0;
                cy = (body_top + rect.bottom() - 52.0) / 2.0;
            }
            let c = pos2(cx, cy);
            paint_dial_r(&clip, c, r, outer, inner, outer >= 1.0);
            tx = c.x + r + ring + 18.0;
        }
        let col_w = (rect.right() - 16.0 - tx) / if two { 2.0 } else { 1.0 };
        let lines_top = if s.dial.is_some() { (cy - line_h * rows as f32 / 2.0).max(body_top - 4.0) } else { body_top };
        for (k, line) in s.lines.iter().take(shown).enumerate() {
            let (col, row) = if two { (k / rows, k % rows) } else { (0, k) };
            paint_line(&clip, pos2(tx + col as f32 * col_w, lines_top + line_h * (row as f32 + 0.5)), line);
        }
        if is_last {
            clip.text(pos2(rect.left() + 16.0, fy), Align2::LEFT_CENTER, "LAST USED", font_bold(11.0), GOLD_PALE);
        }
        clip.text(pos2(rect.right() - 16.0, fy), Align2::RIGHT_CENTER, "Open \u{203a}", font_bold(12.5), GOLD);
    }
    let (width, color) = if hovered { (2.0, GOLD) } else { (1.2, pale_gold_a(115)) };
    shape_stroke(p, rect, 10.0, CUT, Stroke::new(width, color));
}

/// The radius of a dial or progress ring on a one-wide tile, the same on every such tile: as wide
/// as the tile allows (the ring's half-width is a tenth of the radius), 24–36pt.
fn narrow_dial_r(rect: Rect) -> f32 {
    ((rect.width() / 2.0 - 14.0) / 1.1).clamp(DIAL_R * 0.8, DIAL_R * 1.2)
}

/// A narrow tile's picture in `area`: a progress ring (radius `r`, the same as a narrow dial)
/// with its label under it, or a big figure.
fn narrow_feature(p: &egui::Painter, area: Rect, feature: &Feature, r: f32) {
    let centred = |text: &str, f: egui::FontId, c: Color32| {
        let mut job = egui::text::LayoutJob::simple(text.to_string(), f, c, area.width());
        job.halign = egui::Align::Center;
        p.layout_job(job)
    };
    match feature {
        Feature::Progress { frac, centre, label } => {
            let lab = centred(label, font(12.0), GOLD_PALE);
            let k = r / DIAL_R;
            let total = 2.0 * r * 1.1 + 8.0 + lab.size().y;
            let c = pos2(area.center().x, area.center().y - total / 2.0 + r * 1.1);
            paint_arc(p, c, r, 1.0, Stroke::new(6.0 * k, SLOT));
            paint_arc(p, c, r, *frac, Stroke::new(6.0 * k, GOLD));
            p.text(c, Align2::CENTER_CENTER, centre, font_bold(11.0 * k), TEXT);
            p.galley(pos2(c.x, c.y + r * 1.1 + 8.0), lab, GOLD_PALE);
        }
        Feature::Figure { value, unit, label } => {
            let v = centred(value, font_bold(26.0), TEXT);
            let u = centred(unit, font(11.5), MUTED);
            let l = centred(label, font(12.0), GOLD_PALE);
            let total = v.size().y + u.size().y + 6.0 + l.size().y;
            let mut y = area.center().y - total / 2.0;
            let (vh, uh) = (v.size().y, u.size().y);
            p.galley(pos2(area.center().x, y), v, TEXT);
            y += vh;
            p.galley(pos2(area.center().x, y), u, MUTED);
            y += uh + 6.0;
            p.galley(pos2(area.center().x, y), l, GOLD_PALE);
        }
    }
}

/// "COMING SOON" with a thin outline, centred on `c`.
fn coming_soon_label(p: &egui::Painter, c: Pos2) {
    let g = p.layout_no_wrap("COMING SOON".to_string(), font_bold(10.5), GOLD_PALE);
    let lr = Rect::from_center_size(c, vec2(g.size().x + 16.0, 20.0));
    shape_stroke(p, lr, 4.0, 4.0, Stroke::new(1.0, pale_gold_a(110)));
    p.galley(lr.center() - g.size() / 2.0, g, GOLD_PALE);
}

/// A stat line that starts with a number: (the number, the rest as its label).
fn figure(line: &[(String, Tone)]) -> Option<(String, String)> {
    let (first, _) = line.first()?;
    let n = first.trim();
    if n.is_empty() || !n.chars().all(|c| c.is_ascii_digit() || c == ',' || c == '.' || c == '%') {
        return None;
    }
    let rest: String = line[1..].iter().map(|(t, _)| t.as_str()).collect();
    Some((n.to_string(), rest.trim().to_string()))
}

/// A one-wide tile's figures in `area`: lines starting with a number as a big number over a
/// small label (two if they fit), else the first line as centred text.
fn narrow_figures(p: &egui::Painter, area: Rect, lines: &[Vec<(String, Tone)>]) {
    let centred = |text: &str, f: egui::FontId, c: Color32| {
        let mut job = egui::text::LayoutJob::simple(text.to_string(), f, c, area.width());
        job.halign = egui::Align::Center;
        p.layout_job(job)
    };
    let figs: Vec<(String, String)> = lines.iter().map_while(|l| figure(l)).collect();
    if figs.is_empty() {
        if let Some(line) = lines.first() {
            let text: String = line.iter().map(|(t, _)| t.as_str()).collect();
            let color = line.first().map(|(_, t)| line_font(t).1).unwrap_or(MUTED);
            let g = centred(&text, font(12.5), color);
            p.galley(pos2(area.center().x, area.center().y - g.size().y / 2.0), g, color);
        }
        return;
    }
    let blocks: Vec<(std::sync::Arc<egui::Galley>, std::sync::Arc<egui::Galley>)> =
        figs.iter().map(|(n, label)| (centred(n, font_bold(30.0), TEXT), centred(label, font(12.0), MUTED))).collect();
    let height = |b: &(std::sync::Arc<egui::Galley>, std::sync::Arc<egui::Galley>)| b.0.size().y + b.1.size().y;
    let gap = 14.0;
    // as many as fit, at most two
    let mut n = blocks.len().min(2);
    while n > 1 && blocks[..n].iter().map(height).sum::<f32>() + gap * (n - 1) as f32 > area.height() {
        n -= 1;
    }
    let total = blocks[..n].iter().map(height).sum::<f32>() + gap * (n - 1) as f32;
    let mut y = area.center().y - total / 2.0;
    for (num, label) in blocks.into_iter().take(n) {
        let (nh, lh) = (num.size().y, label.size().y);
        p.galley(pos2(area.center().x, y), num, TEXT);
        p.galley(pos2(area.center().x, y + nh), label, MUTED);
        y += nh + lh + gap;
    }
}

/// The dial's radius on a tile `h` cells tall: the usual 30pt up to two rows; taller tiles fill
/// the space between head and footer (or 40% of the width, if that's less), up to 80pt.
fn dial_radius(rect: Rect, h: u16, body_top: f32) -> f32 {
    if h < 3 {
        return DIAL_R;
    }
    let tall = rect.bottom() - 52.0 - body_top;
    let wide = rect.width() * 0.4;
    (tall.min(wide) / 2.0 - 3.0).clamp(DIAL_R, 80.0)
}

#[allow(clippy::too_many_arguments)]
fn planned_tile(p: &egui::Painter, rect: Rect, w: u16, h: u16, name: &str, tagline: &str, blurb: &[&str; 2], icon: Icon) {
    const DIM: f32 = 0.45;
    shape_fill(p, rect, 10.0, CUT, CHARCOAL);
    let clip = p.with_clip_rect(rect.intersect(p.clip_rect()));
    if w == 1 && h >= 2 {
        // "COMING SOON" centred under the icon and name
        let top = narrow_head(&clip, rect, h, name, icon, DIM, None) + 8.0;
        let area = Rect::from_min_max(pos2(rect.left(), top), pos2(rect.right(), rect.bottom() - 12.0));
        coming_soon_label(&clip, area.center());
    } else if w == 1 {
        narrow_head(&clip, rect, h, name, icon, DIM, None);
    } else if h == 1 {
        tile_head(&clip, head_rect(rect), name, tagline, icon, DIM, None);
    } else {
        let head_bottom = tile_head(&clip, rect, name, tagline, icon, DIM, None);
        let mut y = head_bottom + 18.0;
        let wrap = rect.width() - 32.0;
        for line in blurb {
            let g = clip.layout(line.to_string(), font(12.5), MUTED.gamma_multiply(DIM), wrap);
            let gh = g.size().y;
            clip.galley(pos2(rect.left() + 16.0, y), g, MUTED);
            y += gh + 2.0;
        }
        let fy = tile_footer_line(&clip, rect);
        clip.text(pos2(rect.left() + 16.0, fy), Align2::LEFT_CENTER, "In development", font(12.0), MUTED);
        let g = clip.layout_no_wrap("COMING SOON".to_string(), font_bold(10.5), GOLD_PALE);
        coming_soon_label(&clip, pos2(rect.right() - 16.0 - (g.size().x + 16.0) / 2.0, fy));
    }
    shape_stroke(p, rect, 10.0, CUT, Stroke::new(1.2, BORDER));
}

/// Simple line-art icons for the tools, designed on a 48-unit square.
fn paint_icon(p: &egui::Painter, r: Rect, icon: Icon, dim: f32) {
    let k = r.width() / 48.0;
    let at = |x: f32, y: f32| r.min + vec2(x * k, y * k);
    let pale = Stroke::new(2.2, GOLD_PALE.gamma_multiply(dim));
    let faint = Stroke::new(2.2, GOLD_PALE.gamma_multiply(dim * 0.5));
    let gold = Stroke::new(2.2, GOLD.gamma_multiply(dim));
    match icon {
        Icon::Blueprint => {
            for v in [18.0, 30.0] {
                p.line_segment([at(6.0, v), at(42.0, v)], faint);
                p.line_segment([at(v, 6.0), at(v, 42.0)], faint);
            }
            p.rect_stroke(Rect::from_min_max(at(6.0, 6.0), at(42.0, 42.0)), 0.0, pale, egui::StrokeKind::Middle);
            p.line(vec![at(12.0, 36.0), at(22.0, 24.0), at(28.0, 31.0), at(36.0, 21.0)], gold);
        }
        Icon::Industry => {
            p.circle_stroke(at(24.0, 24.0), 7.0 * k, pale);
            p.circle_stroke(at(24.0, 24.0), 14.0 * k, faint);
            for i in 0..8 {
                let d = Vec2::angled(i as f32 * std::f32::consts::FRAC_PI_4);
                let c = at(24.0, 24.0);
                p.line_segment([c + d * 13.0 * k, c + d * 19.0 * k], pale);
            }
        }
        Icon::Planet => {
            p.circle_stroke(at(24.0, 24.0), 12.0 * k, pale);
            let tilt = (-18f32).to_radians();
            let ring: Vec<Pos2> = (0..=48)
                .map(|i| {
                    let t = i as f32 / 48.0 * std::f32::consts::TAU;
                    let (x, y) = (21.0 * t.cos(), 7.0 * t.sin());
                    at(24.0 + x * tilt.cos() - y * tilt.sin(), 24.0 + x * tilt.sin() + y * tilt.cos())
                })
                .collect();
            p.line(ring, faint);
            p.circle_filled(at(38.0, 12.0), 2.4 * k, GOLD.gamma_multiply(dim));
        }
        Icon::Mining => {
            for (x, y) in [(6.0, 10.0), (6.0, 22.0), (12.0, 6.0)] {
                p.line_segment([at(x, y), at(29.0, 27.0)], Stroke::new(2.2, GOLD.gamma_multiply(dim * 0.75)));
            }
            let rock = [(30.0, 26.0), (37.0, 23.0), (43.0, 27.0), (44.0, 35.0), (38.0, 40.0), (30.0, 39.0), (27.0, 32.0)];
            let mut pts: Vec<Pos2> = rock.iter().map(|&(x, y)| at(x, y)).collect();
            pts.push(pts[0]);
            p.line(pts, pale);
        }
        Icon::Market => {
            // awning, scalloped edge, posts and counter, and a gold price tag
            p.line(vec![at(10.0, 8.0), at(38.0, 8.0), at(42.0, 16.0), at(6.0, 16.0), at(10.0, 8.0)], pale);
            let scallops: Vec<Pos2> = (0..=36)
                .map(|i| {
                    let x = 6.0 + i as f32;
                    let t = (x - 6.0) / 6.0 * std::f32::consts::PI;
                    at(x, 16.0 + 2.5 * t.sin().abs())
                })
                .collect();
            p.line(scallops, pale);
            p.line_segment([at(10.0, 20.0), at(10.0, 42.0)], faint);
            p.line_segment([at(38.0, 20.0), at(38.0, 42.0)], faint);
            p.line_segment([at(6.0, 42.0), at(42.0, 42.0)], faint);
            p.line(vec![at(19.0, 27.0), at(27.0, 27.0), at(31.0, 31.5), at(27.0, 36.0), at(19.0, 36.0), at(19.0, 27.0)], gold);
            p.circle_filled(at(22.5, 31.5), 1.6 * k, GOLD.gamma_multiply(dim));
        }
        Icon::Vault => {
            // door, hinges, and a gold wheel handle
            p.rect_stroke(Rect::from_min_max(at(6.0, 6.0), at(42.0, 42.0)), 0.0, pale, egui::StrokeKind::Middle);
            p.line_segment([at(6.0, 14.0), at(10.0, 14.0)], faint);
            p.line_segment([at(6.0, 34.0), at(10.0, 34.0)], faint);
            p.circle_stroke(at(25.0, 24.0), 11.0 * k, faint);
            p.circle_stroke(at(25.0, 24.0), 4.0 * k, gold);
            for (a, b) in [((25.0, 20.0), (25.0, 14.0)), ((25.0, 28.0), (25.0, 34.0)), ((21.0, 24.0), (15.0, 24.0)), ((29.0, 24.0), (35.0, 24.0))] {
                p.line_segment([at(a.0, a.1), at(b.0, b.1)], gold);
            }
        }
    }
}

// ------------------------------------------------------------------ characters
#[derive(Clone, Copy, PartialEq)]
enum CharState {
    Ok,
    /// The login lapsed or was revoked: nothing syncs.
    Lapsed,
    /// Syncs, but logged in before some newer permissions were asked for.
    Outdated,
}

fn char_state(a: &esi::Account) -> CharState {
    if a.needs_login {
        CharState::Lapsed
    } else if !a.missing_scopes.is_empty() {
        CharState::Outdated
    } else {
        CharState::Ok
    }
}

fn synced_text(sh: &Shared) -> String {
    if sh.sync.is_some() {
        "Syncing\u{2026}".to_string()
    } else if let Some(t) = &sh.last_synced {
        format!("Synced {t}")
    } else {
        "Not synced yet".to_string()
    }
}

#[allow(clippy::too_many_arguments)]
fn char_tile(ui: &Ui, p: &egui::Painter, rect: Rect, w: u16, h: u16, a: &esi::Account, state: CharState, status: &str, hovered: bool, id: egui::Id, test: bool) {
    let flagged = state != CharState::Ok;
    let border = match state {
        _ if flagged && hovered => GOLD_PALE,
        CharState::Lapsed => MISSING_WARN,
        _ => SLOT_BORDER,
    };
    shape(p, rect, 8.0, CUT_SMALL, SLOT, Stroke::new(1.2, border));
    let size = if w == 1 { (rect.height() - 34.0).clamp(28.0, 52.0) } else if h >= 2 { 56.0 } else { 40.0 };
    let centre = if w == 1 {
        rect.center()
    } else if h >= 2 {
        pos2(rect.left() + 16.0 + size / 2.0, rect.top() + 16.0 + size / 2.0)
    } else {
        pos2(rect.left() + 16.0 + size / 2.0, rect.center().y)
    };
    let av = Rect::from_center_size(centre, Vec2::splat(size));
    let initials: String = a.name.split_whitespace().take(2).filter_map(|w| w.chars().next()).collect();
    shape_fill(p, av, size / 2.0, size * 0.18, SLOT_LIT);
    p.text(av.center(), Align2::CENTER_CENTER, initials.to_uppercase(), font_bold(size * 0.36), GOLD_PALE);
    if flagged {
        // "!" badge on the avatar's corner; a lapsed login pulses gently (Animations on).
        let c = pos2(av.right() - size * 0.06, av.top() + size * 0.06);
        let pulse = state == CharState::Lapsed && !hovered && animations() && !test;
        let k = if pulse {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
            let t = ui.input(|i| i.time);
            1.0 + 0.09 * (1.0 - (t * std::f64::consts::TAU / 2.4).cos()) as f32
        } else {
            1.0
        };
        let color = if state == CharState::Lapsed { MISSING_WARN } else { GOLD };
        p.circle_filled(c, 9.0 * k, SLOT);
        p.circle_filled(c, 7.0 * k, color);
        p.text(c, Align2::CENTER_CENTER, "!", font_bold(10.0 * k), GROUND);
    }
    if w == 1 {
        return;
    }
    let tx = av.right() + 12.0;
    let name_area = Rect::from_min_max(pos2(tx, av.center().y - 18.0), pos2(rect.right() - 14.0, av.center().y - 1.0));
    marquee(ui, p, name_area, &a.name, font_bold(13.5), TEXT, SLOT, hovered, id, test);
    let status_color = match state {
        CharState::Lapsed => MISSING_WARN,
        CharState::Outdated => GOLD_PALE,
        CharState::Ok => MUTED,
    };
    p.text(pos2(tx, av.center().y + 1.0), Align2::LEFT_TOP, status, font(11.5), status_color);
    if h >= 2 {
        // what it syncs, or what's wrong
        let wrap = rect.width() - 32.0;
        let mut y = av.bottom() + 14.0;
        let mut line = |text: &str, color: Color32, bold: bool| {
            let g = p.layout(text.to_string(), if bold { font_bold(12.0) } else { font(12.0) }, color, wrap);
            let gh = g.size().y;
            if y + gh < rect.bottom() - 8.0 {
                p.galley(pos2(rect.left() + 16.0, y), g, color);
            }
            y += gh + 3.0;
        };
        match state {
            CharState::Ok => {
                line("Syncs blueprints, jobs, skills, PI and implants.", MUTED, false);
                line("Shared by all tools.", MUTED, false);
            }
            CharState::Lapsed => {
                line("Nothing syncs for this character until it logs in again.", MISSING_WARN, false);
                line("Click to log in again.", MUTED, false);
            }
            CharState::Outdated => {
                for scope in &a.missing_scopes {
                    let (perm, tool) = esi::scope_use(scope);
                    line(perm, GOLD_PALE, true);
                    line(tool, MUTED, false);
                }
            }
        }
    }
}

/// The chip's hover: the full name, then how it syncs, or what's wrong and what it affects.
fn char_tooltip(ui: &mut Ui, a: &esi::Account, state: CharState, synced: &str) {
    ui.set_max_width(320.0);
    ui.label(egui::RichText::new(&a.name).font(font_bold(12.5)).color(TEXT));
    let small = |ui: &mut Ui, text: &str, color: Color32| {
        ui.label(egui::RichText::new(text).font(font(12.0)).color(color));
    };
    match state {
        CharState::Lapsed => {
            small(ui, "Login has lapsed, so nothing syncs for this character.", MISSING_WARN);
            small(ui, "Click to log in again.", MUTED);
        }
        CharState::Outdated => {
            small(ui, &with_what(synced, "blueprints"), MUTED);
            ui.add_space(2.0);
            egui::Grid::new(("scopes", a.character_id)).num_columns(2).spacing(vec2(14.0, 2.0)).show(ui, |ui| {
                for scope in &a.missing_scopes {
                    let (perm, tool) = esi::scope_use(scope);
                    ui.label(egui::RichText::new(perm).font(font_bold(12.0)).color(GOLD_PALE));
                    ui.label(egui::RichText::new(tool).font(font(12.0)).color(MUTED));
                    ui.end_row();
                }
            });
            ui.add_space(2.0);
            small(ui, "Click to log in again.", MUTED);
        }
        CharState::Ok => small(ui, &with_what(synced, "blueprints, jobs, skills, PI and implants"), MUTED),
    }
}

/// "Synced 21:42 · blueprints" after a sync; just "Syncing…" / "Not synced yet" otherwise.
fn with_what(synced: &str, what: &str) -> String {
    if synced.starts_with("Synced") { format!("{synced} \u{b7} {what}") } else { synced.to_string() }
}

// ------------------------------------------------------------------ links
/// A button on the hub that opens a website (e.g. Janice), saved in settings.json as `hub_links`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Link {
    /// Its place on the hub grid (`link:<id>`); given out on load to links saved before ids.
    #[serde(default)]
    pub id: u64,
    pub title: String,
    pub url: String,
    /// Draw the site's icon in Solus Gold (default), else in its own colours.
    #[serde(default = "yes")]
    pub gold: bool,
}

fn yes() -> bool {
    true
}

pub struct HubState {
    links: Vec<Link>,
    /// Website icons (fetched once, cached in the icons folder; the arrow shows until then).
    icons: Icons,
    dialog: Option<LinkDialog>,
    /// Where everything sits on the hub.
    layout: Layout,
    /// The item being dragged or resized.
    drag: Option<GridDrag>,
    /// Columns on screen last frame (for the columns box in Preferences).
    shown_cols: u16,
    test: bool,
}

struct LinkDialog {
    /// Editing this link (None = adding).
    editing: Option<usize>,
    title: String,
    url: String,
    gold: bool,
    focus: bool,
}

/// What the user typed as a link, as a web address: "https://" added if there's no scheme.
pub fn normalise_url(url: &str) -> String {
    let u = url.trim();
    if u.is_empty() || u.contains("://") { u.to_string() } else { format!("https://{u}") }
}

/// Looks like a web address: http(s), a host with a dot in it, no spaces.
pub fn valid_url(url: &str) -> bool {
    let u = normalise_url(url);
    !u.contains(char::is_whitespace) && origin(&u).is_some_and(|o| o.split_once("://").is_some_and(|(_, h)| h.contains('.') && !h.starts_with('.') && !h.ends_with('.')))
}

impl HubState {
    pub fn new(sh: &mut Shared) -> Self {
        let saved = sh.settings.get::<Vec<Link>>("hub_links");
        let first_run = saved.is_none();
        // Janice is the example, added on first run only (so removing it sticks)
        let mut links = saved.unwrap_or_else(|| vec![Link { id: 1, title: "Janice".into(), url: "https://janice.e-351.com".into(), gold: true }]);
        let given = give_ids(&mut links);
        let layout = sh.settings.get::<Layout>("hub_layout").unwrap_or_default();
        let state = Self { links, icons: Icons::new(sh.dir.join("icons"), sh.ctx.clone()), dialog: None, layout, drag: None, shown_cols: 1, test: sh.test };
        if (first_run || given) && !sh.test {
            state.save_links(sh);
        }
        state
    }

    fn save_links(&self, sh: &mut Shared) {
        sh.settings.set("hub_links", &self.links);
        sh.settings.save();
    }

    fn save_layout(&self, sh: &mut Shared) {
        if self.test {
            return;
        }
        sh.settings.set("hub_layout", &self.layout);
        sh.settings.save();
    }

    fn next_link_id(&self) -> u64 {
        self.links.iter().map(|l| l.id).max().unwrap_or(0) + 1
    }

    /// For Preferences: lock the layout, or put everything back where it started.
    pub fn locked(&self) -> bool {
        self.layout.locked
    }

    pub fn set_locked(&mut self, sh: &mut Shared, on: bool) {
        self.layout.locked = on;
        self.save_layout(sh);
    }

    pub fn columns(&self) -> Columns {
        self.layout.columns
    }

    pub fn shown_cols(&self) -> u16 {
        self.shown_cols
    }

    pub fn set_columns(&mut self, sh: &mut Shared, columns: Columns) {
        self.layout.columns = columns;
        self.save_layout(sh);
    }

    pub fn reset_layout(&mut self, sh: &mut Shared) {
        self.layout = Layout::default();
        self.drag = None;
        self.save_layout(sh);
    }
}

/// Gives links saved before ids (id 0) an id of their own. Returns true if any were given.
fn give_ids(links: &mut [Link]) -> bool {
    let mut next = links.iter().map(|l| l.id).max().unwrap_or(0) + 1;
    let mut seen = std::collections::HashSet::new();
    let mut given = false;
    for l in links.iter_mut() {
        if l.id == 0 || !seen.insert(l.id) {
            l.id = next;
            seen.insert(next);
            next += 1;
            given = true;
        }
    }
    given
}

#[allow(clippy::too_many_arguments)]
fn link_tile(ui: &Ui, p: &egui::Painter, rect: Rect, w: u16, link: &Link, icon: Option<&TextureHandle>, hovered: bool, id: egui::Id, test: bool) {
    let bg = if hovered { SLOT_LIT } else { SLOT };
    shape(p, rect, 8.0, CUT_SMALL, bg, Stroke::new(1.2, if hovered { GOLD_PALE } else { SLOT_BORDER }));
    let size = if w == 1 { 30.0 } else { 24.0 };
    let ir = if w == 1 { Rect::from_center_size(rect.center(), Vec2::splat(size)) } else { Rect::from_min_size(pos2(rect.left() + 16.0, rect.center().y - size / 2.0), Vec2::splat(size)) };
    let mut right = ir.right();
    match icon {
        Some(t) => {
            let r = crisp_rect(ir.center(), size, t.size(), ui.ctx().pixels_per_point());
            p.image(t.id(), r, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
            right = right.max(r.right());
        }
        None => {
            p.text(ir.center(), Align2::CENTER_CENTER, "\u{2197}", font_bold(size * 0.8), GOLD);
        }
    }
    if w == 1 {
        return;
    }
    let tx = right + 12.0;
    let area = Rect::from_min_max(pos2(tx, rect.center().y - 18.0), pos2(rect.right() - 14.0, rect.center().y - 1.0));
    marquee(ui, p, area, &link.title, font_bold(13.5), TEXT, bg, hovered, id, test);
    let host = origin(&link.url).and_then(|o| o.split_once("://").map(|(_, h)| h.to_string())).unwrap_or_default();
    let host = elide(p, &host, font(11.5), rect.right() - 14.0 - tx);
    p.text(pos2(tx, rect.center().y + 1.0), Align2::LEFT_TOP, host, font(11.5), MUTED);
}

/// Where to draw an icon `tex` pixels big in a `max` point square at `centre`: shrunk to fit if
/// it's bigger, but if it's smaller, the nearest whole multiple of its pixels (up to a third
/// past the square), on the
/// screen's pixel grid, so a 16px favicon stays sharp rather than smudged.
fn crisp_rect(centre: Pos2, max: f32, tex: [usize; 2], ppp: f32) -> Rect {
    let native = tex[0].max(tex[1]).max(1) as f32;
    let target = max * ppp;
    let px = if native >= target {
        target
    } else {
        // nearest whole multiple, allowed up to a third past the box
        let mut k = (target / native).round().max(1.0);
        if k > 1.0 && native * k > target * 1.34 {
            k -= 1.0;
        }
        native * k
    };
    let k = px / native / ppp;
    let size = vec2(tex[0] as f32 * k, tex[1] as f32 * k);
    let min = centre - size / 2.0;
    let min = pos2((min.x * ppp).round() / ppp, (min.y * ppp).round() / ppp);
    Rect::from_min_size(min, size)
}

/// "+ Add character" / "+ Add link": an outline, and just "+" at one cell wide.
fn add_tile(p: &egui::Painter, rect: Rect, w: u16, label: &str, hovered: bool) {
    shape_stroke(p, rect, 8.0, CUT_SMALL, Stroke::new(1.2, if hovered { GOLD_PALE } else { BORDER }));
    let color = if hovered { TEXT } else { MUTED };
    if w == 1 {
        p.text(rect.center(), Align2::CENTER_CENTER, "+", font_bold(24.0), color);
    } else {
        p.text(rect.center(), Align2::CENTER_CENTER, label, font_bold(12.5), color);
    }
}

fn add_chip_w(ui: &mut Ui, label: &str, w: f32, h: f32) -> egui::Response {
    let g = ui.painter().layout_no_wrap(label.to_string(), font_bold(12.5), MUTED);
    let (rect, resp) = ui.allocate_exact_size(vec2(w.max(g.size().x + 28.0), h), Sense::click());
    let color = if resp.hovered() { GOLD_PALE } else { BORDER };
    shape_stroke(ui.painter(), rect, 8.0, CUT_SMALL, Stroke::new(1.2, color));
    ui.painter().galley(rect.center() - g.size() / 2.0, g, if resp.hovered() { TEXT } else { MUTED });
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Add / edit a link: Title and Link, with "https://" added if it's left off.
fn link_dialog(ctx: &egui::Context, sh: &mut Shared, st: &mut HubState) {
    let next_id = st.next_link_id();
    let Some(d) = &mut st.dialog else { return };
    let mut done: Option<bool> = None; // Some(true) = save
    let ok = !d.title.trim().is_empty() && valid_url(&d.url);
    let r = egui::Modal::new(egui::Id::unique("hub_link_dialog")).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.label(egui::RichText::new(if d.editing.is_some() { "Edit link" } else { "Add link" }).font(font_bold(16.0)));
        ui.label(egui::RichText::new("A button on the hub that opens a website in your browser.").color(MUTED).font(font(12.0)));
        ui.add_space(8.0);
        ui.label(egui::RichText::new("Title").color(MUTED).font(font(12.0)));
        let t = ui.add(egui::TextEdit::singleline(&mut d.title).hint_text("e.g. Janice").desired_width(f32::INFINITY));
        if d.focus {
            t.request_focus();
            d.focus = false;
        }
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Link").color(MUTED).font(font(12.0)));
        let u = ui.add(egui::TextEdit::singleline(&mut d.url).hint_text("e.g. https://janice.e-351.com").desired_width(f32::INFINITY));
        let bad = !d.url.trim().is_empty() && !valid_url(&d.url);
        ui.label(egui::RichText::new(if bad { "That doesn't look like a web address." } else { " " }).color(MISSING_WARN).font(font(11.5)));
        ui.checkbox(&mut d.gold, "Show the site's icon in Solus Gold").on_hover_text("Untick to show the icon in the site's own colours");
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let label = if d.editing.is_some() { "Save" } else { "Add" };
            if ui.add_enabled_ui(ok, |ui| shaped_button(ui, label, true, 28.0)).inner.clicked() {
                done = Some(true);
            }
            if shaped_button(ui, "Cancel", false, 28.0).clicked() {
                done = Some(false);
            }
        });
        if ok && (t.lost_focus() || u.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            done = Some(true);
        }
    });
    if r.should_close() && done.is_none() {
        done = Some(false);
    }
    match done {
        Some(true) => {
            let id = match d.editing {
                Some(i) if i < st.links.len() => st.links[i].id,
                _ => next_id,
            };
            let link = Link { id, title: d.title.trim().to_string(), url: normalise_url(&d.url), gold: d.gold };
            match d.editing {
                Some(i) if i < st.links.len() => st.links[i] = link,
                _ => st.links.push(link),
            }
            st.dialog = None;
            st.save_links(sh);
        }
        Some(false) => st.dialog = None,
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_addresses() {
        assert_eq!(normalise_url(" janice.e-351.com "), "https://janice.e-351.com");
        assert_eq!(normalise_url("http://x.y/z"), "http://x.y/z");
        assert!(valid_url("janice.e-351.com"));
        assert!(valid_url("https://evemaps.dotlan.net/map"));
        assert!(!valid_url("adam4eve"));
        assert!(!valid_url("not a url.com"));
        assert!(!valid_url("ftp://files.example.com"));
    }

    #[test]
    fn links_get_ids() {
        let mut links: Vec<Link> = serde_json::from_str(r#"[{"title":"A","url":"https://a.b"},{"title":"B","url":"https://b.c"},{"id":1,"title":"C","url":"https://c.d"}]"#).unwrap();
        assert!(give_ids(&mut links));
        let ids: Vec<u64> = links.iter().map(|l| l.id).collect();
        assert_eq!(ids, vec![2, 3, 1]);
        assert!(!give_ids(&mut links), "only once");
    }

    #[test]
    fn small_favicons_scale_by_whole_pixels() {
        // 16px icon, 30pt box at 150% (45 screen pixels): three times, 48px (32pt)
        let r = crisp_rect(pos2(100.0, 100.0), 30.0, [16, 16], 1.5);
        assert!((r.width() * 1.5 - 48.0).abs() < 0.01);
        // at 100%: doubled, 32pt
        assert!((crisp_rect(pos2(0.0, 0.0), 30.0, [16, 16], 1.0).width() - 32.0).abs() < 0.01);
        // 24pt box at 150% (36px): 2.25 rounds to twice, 32px
        assert!((crisp_rect(pos2(0.0, 0.0), 24.0, [16, 16], 1.5).width() * 1.5 - 32.0).abs() < 0.01);
        assert!(((r.min.x * 1.5) - (r.min.x * 1.5).round()).abs() < 0.01, "on the pixel grid");
        // big icons just fit the box
        assert!((crisp_rect(pos2(0.0, 0.0), 24.0, [128, 128], 1.0).width() - 24.0).abs() < 0.01);
        // a 32px icon at 100%: already bigger than 30pt
        assert!((crisp_rect(pos2(0.0, 0.0), 30.0, [32, 32], 1.0).width() - 30.0).abs() < 0.01);
    }

    #[test]
    fn planned_ids_are_not_built_tools() {
        for p in &PLANNED {
            assert!(!["collection", "industry", "pi", "fleet"].contains(&p.id));
        }
    }
}
