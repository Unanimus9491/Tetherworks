//! The hub: a tile per tool (live stats on built tools, "Coming soon" on planned ones), the EVE
//! characters every tool shares, and buttons for websites, all on a grid of cells in sections
//! you arrange: drag to place, drop on another to swap, drag the corner to resize, right-click
//! to edit or hide. Hidden items wait in a tray at the bottom of the window.
//! The layout logic is in hub_grid.rs (plan: claude/hub-grid.md).

use super::hub_grid::{self as grid, Band, Columns, DropKind, Grid, Kind, Layout, Placed};
use serde::{Deserialize, Serialize};
use tetherworks_core::character::{Training, isk, skill_label, time_left};
use tetherworks_core::esi;
use tetherworks_core::gamedata as data;
use tetherworks_core::icons::{Icons, gold_silhouette, origin, read_picture};
use tetherworks_core::settings::Settings;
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

/// The hidden-items tray, docked to the bottom of the window: a tab, and a drawer when it's open.
const TRAY_TAB: Vec2 = vec2(176.0, 32.0);
const TRAY_TAB_RIGHT: f32 = 26.0;
const TRAY_DRAWER: f32 = 86.0;
const TRAY_FILL: Color32 = Color32::from_rgb(0x14, 0x13, 0x12);
const TRAY_SLIDE_SECS: f64 = 0.18;
const CHIP_H: f32 = 44.0;

/// Setting: the donation line was closed on the hub, for good.
const DONATE_DISMISSED: &str = "donate_dismissed";
const DONATE_H: f32 = 34.0;

/// Draws the hub. Returns the index of a tool to open, if one was clicked.
pub fn show(ui: &mut Ui, sh: &mut Shared, tools: &[Box<dyn Tool>], state: &mut HubState) -> Option<usize> {
    state.icons.poll(ui.ctx());
    let mut open = None;
    egui::CentralPanel::default_margins()
        .frame(egui::Frame::new().fill(GROUND).inner_margin(egui::Margin { left: 16, right: 16, top: 6, bottom: 0 }))
        .show(ui, |ui| {
            sh.rename_notice(ui);
            sh.update_banner(ui);
            let view_h = ui.available_height();
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let top = ui.cursor().top();
                let spacing = ui.spacing().item_spacing;
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 16, bottom: 24 }).show(ui, |ui| {
                    ui.spacing_mut().item_spacing = spacing;
                    header(ui);
                    open = board(ui, sh, tools, state);
                });
                // room under everything for the tray, so nothing is stuck behind it
                let tray = !state.layout.hidden.is_empty();
                let donate = donate_shown(&sh.settings);
                // in a narrow window the tab would cover the end of the donation line
                let tab = if tray && (!donate || ui.available_width() < 900.0) { TRAY_TAB.y } else { 0.0 };
                let below = tab + if tray && state.tray_open { TRAY_DRAWER } else { 0.0 };
                if donate {
                    // at the bottom of the window, or after everything when the hub scrolls
                    let used = ui.cursor().top() - top;
                    ui.add_space((view_h - used - DONATE_H - below - 1.0).max(0.0));
                    if donate_note(ui) {
                        sh.settings.set(DONATE_DISMISSED, true);
                        sh.settings.save();
                    }
                }
                ui.add_space(below);
            });
        });
    tray(ui.ctx(), sh, tools, state);
    link_dialog(ui.ctx(), sh, state);
    edit_dialog(ui.ctx(), sh, tools, state);
    open
}

/// Whether the hub still shows the donation line (Help › About always does).
fn donate_shown(settings: &Settings) -> bool {
    !settings.get::<bool>(DONATE_DISMISSED).unwrap_or(false)
}

/// The line asking for ISK donations, wrapped to `wrap` points.
pub fn donate_text(wrap: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = wrap;
    for (t, c) in [("If you find Tetherworks helpful, consider donating ISK to ", MUTED), ("Unanimus", GOLD_PALE), (" in game. o7", MUTED)] {
        job.append(t, 0.0, egui::TextFormat::simple(font(11.5), c));
    }
    job
}

/// The donation line at the end of the hub, with a × while it's hovered. Returns true when the ×
/// is clicked.
fn donate_note(ui: &mut Ui) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), DONATE_H), Sense::hover());
    let g = ui.painter().layout_job(donate_text(f32::INFINITY));
    let text = Rect::from_center_size(rect.center(), g.size());
    ui.painter().galley(text.min, g, MUTED);
    let x = Rect::from_center_size(pos2(text.right() + 16.0, rect.center().y), Vec2::splat(20.0));
    if !ui.rect_contains_pointer(text.union(x).expand(6.0)) {
        return false;
    }
    let r = ui.interact(x, ui.scope_id().with("hub_donate_close"), Sense::click());
    ui.painter().text(x.center(), Align2::CENTER_CENTER, "\u{d7}", font_bold(14.0), if r.hovered() { TEXT } else { MUTED });
    r.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Hide this line for good. It stays in Help \u{203a} About.").clicked()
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
#[derive(Clone, Copy, Debug, PartialEq)]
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

/// A grid item's name and kind, for the tray, the Hub menu and its Edit window.
fn describe(sh: &Shared, tools: &[Box<dyn Tool>], links: &[Link], thing: Thing) -> (String, &'static str) {
    match thing {
        Thing::Tool(i) => (tools[i].name().to_string(), if usable(tools[i].as_ref(), sh) { "Tool" } else { "Tool \u{b7} Coming soon" }),
        Thing::Planned(j) => (PLANNED[j].name.to_string(), "Tool \u{b7} Coming soon"),
        Thing::Char(a) => (sh.accounts.get(a).map(|a| a.name.clone()).unwrap_or_default(), "Character"),
        Thing::Link(k) => (links.get(k).map(|l| l.title.clone()).unwrap_or_default(), "Link"),
        Thing::AddChar => ("Add character".to_string(), "Button"),
        Thing::AddLink => ("Add link".to_string(), "Button"),
    }
}

/// A grid item's icon, avatar or favicon on its own, filling `rect`.
fn paint_mini(ui: &Ui, p: &egui::Painter, sh: &Shared, tools: &[Box<dyn Tool>], st: &mut HubState, thing: Thing, rect: Rect) {
    match thing {
        Thing::Tool(i) => paint_icon(p, rect, tools[i].icon(), if usable(tools[i].as_ref(), sh) { 1.0 } else { 0.6 }),
        Thing::Planned(j) => paint_icon(p, rect, PLANNED[j].icon, 0.6),
        Thing::Char(a) => {
            if let Some(acc) = sh.accounts.get(a) {
                let portrait = st.portrait(acc.character_id);
                paint_avatar(p, rect, &acc.name, portrait.as_ref());
            }
        }
        Thing::Link(k) => {
            let Some(link) = st.links.get(k).cloned() else { return };
            let icon = st.link_icon(&link);
            paint_site_icon(ui, p, rect.shrink(1.0), icon.as_ref());
        }
        Thing::AddChar | Thing::AddLink => paint_add_icon(p, rect, thing, MUTED),
    }
}

/// Something clicked or chosen this frame, carried out once the grid is drawn.
enum Act {
    OpenTool(usize),
    Login,
    OpenUrl(String),
    AddLink,
    /// Opens an item's Edit window.
    Edit(String),
    Hide(String),
    RemoveLink(usize),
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
    /// Its section, or None when it's coming out of the tray.
    from: Option<usize>,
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
    if st.test
        && st.edit.is_none()
        && let Ok(id) = std::env::var("BPO_TEST_EDIT")
    {
        st.open_edit(id, &things); // screenshots: BPO_TEST_EDIT=<grid id> shows its Edit window
    }
    let avail = ui.available_width();
    let dragging = st.drag.is_some();
    // an item coming out of the tray needs columns enough for itself
    let from_tray = st.drag.as_ref().filter(|d| d.from.is_none()).map_or(1, |d| d.size.0);
    let g = st.layout.grid_for(avail, dragging, from_tray);
    st.shown_cols = st.layout.grid(avail, false).cols;
    if let Some(id) = st.place.take() {
        dirty |= st.layout.place_first_free(&ids, st.shown_cols, &id);
    }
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
                item(ui, &cx, st, i, p, r, thing, moving.as_deref() == Some(p.id.as_str()), &mut acts);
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
            if let (true, Some(from)) = (d.resize, d.from) {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeNwSe);
                let (dw, dh) = g.cells(ptr.x - d.start.x, ptr.y - d.start.y);
                let want = (d.size.0 as i32 + dw, d.size.1 as i32 + dh);
                let now = st.layout.items.get(&d.id).map(|s| (s.w, s.h));
                if let Some((w, h)) = st.layout.nearest_size(&bands, g.cols, from, &d.id, d.kind, want)
                    && now != Some((w, h))
                {
                    st.layout.resize(&bands, from, &d.id, w, h);
                    dirty = true;
                }
            } else {
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                let (w, h) = st.layout.items.get(&d.id).map(|s| (s.w.min(g.cols), s.h)).unwrap_or(d.size);
                // from the tray it's held near its top, at the size it will be on the hub
                let (size, grab) = match d.from {
                    Some(_) => (d.rect_size, d.grab),
                    None => {
                        let size = g.rect(Pos2::ZERO, 0, 0, w, h).size();
                        (size, vec2(size.x / 2.0, (size.y / 2.0).min(40.0)))
                    }
                };
                let top_left = ptr - grab;
                // the open drawer covers the hub: letting go over it puts nothing down
                let view = ui.clip_rect();
                let view_bottom = if st.tray_open && !st.layout.hidden.is_empty() { ui.ctx().content_rect().bottom() - TRAY_DRAWER } else { view.bottom() };
                let to = if ptr.y > view_bottom { None } else { band_under(&boards, ptr) };
                // out of the tray, it has to be over a section, or near one
                let to = to.filter(|&t| d.from.is_some() || boards[t].expand2(vec2(f32::INFINITY, 60.0)).contains(ptr));
                let plan = to.and_then(|to| {
                    let (c, r) = g.snap(boards[to].min, top_left);
                    match d.from {
                        Some(from) => st.layout.plan(&bands, g.cols, &d.id, from, to, c, r),
                        None => st.layout.plan_from_tray(&bands, g.cols, &d.id, to, c, r),
                    }
                });
                if let Some(plan) = plan {
                    let color = match plan.kind {
                        DropKind::Move => GOLD,
                        DropKind::Swap(_) => GOLD_PALE,
                        DropKind::Blocked => MISSING_WARN,
                    };
                    let land = g.rect(boards[plan.to].min, plan.c, plan.r, plan.w, plan.h).expand(4.0);
                    shape_stroke(ui.painter(), land, 10.0, CUT, Stroke::new(2.0, color));
                    if let (DropKind::Swap(other), Some(from)) = (&plan.kind, d.from)
                        && let (Some(q), Some(o)) = (bands[from].get(&d.id), bands[plan.to].get(other))
                    {
                        // where the other item goes: the dragged one's old place
                        let back = g.rect(boards[from].min, q.c, q.r, o.w, o.h).expand(4.0);
                        shape_stroke(ui.painter(), back, 10.0, CUT, Stroke::new(1.5, pale_gold_a(150)));
                    }
                    if !down {
                        dirty |= match d.from {
                            Some(from) => st.layout.apply(&bands, &d.id, from, &plan),
                            None => st.layout.place(&d.id, &plan),
                        };
                    }
                }
                // the item itself, under the pointer
                if let Some(thing) = thing_of(&d.id) {
                    let fg = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("hub_drag")));
                    let r = Rect::from_min_size(top_left, size);
                    fg.rect_filled(r.translate(vec2(0.0, 10.0)).expand(2.0), 12.0, Color32::from_black_alpha(90));
                    paint_thing(ui, &fg, &cx, st, thing, r, w, h, true, ui.scope_id().with(("hub_ghost", &d.id)));
                }
                // near the top or bottom edge, the hub scrolls
                let edge = auto_scroll(ptr.y, view.top(), view_bottom);
                if edge != 0.0 {
                    let dt = ui.input(|i| i.stable_dt).min(0.05);
                    ui.scroll_with_delta_animation(vec2(0.0, edge * dt), egui::style::ScrollAnimation::none());
                    ui.ctx().request_repaint();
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
            Act::AddLink => st.dialog = Some(LinkFields::new(None)),
            Act::Edit(id) => st.open_edit(id, &things),
            Act::Hide(id) => {
                st.layout.hide(&id);
                dirty = true;
            }
            Act::RemoveLink(k) => {
                st.remove_link(sh, k);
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

/// How fast the hub scrolls while something is dragged at height `y` of a view from `top` to
/// `bottom`, in points a second: positive shows what's above.
fn auto_scroll(y: f32, top: f32, bottom: f32) -> f32 {
    const EDGE: f32 = 48.0;
    const SPEED: f32 = 900.0;
    if y < top + EDGE {
        SPEED * ((top + EDGE - y) / EDGE).min(1.0)
    } else if y > bottom - EDGE && y <= bottom {
        -SPEED * ((y - bottom + EDGE) / EDGE).min(1.0)
    } else {
        0.0
    }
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
        // drawn, as the font has no "⋯"
        for dx in [-5.0, 0.0, 5.0] {
            ui.painter().circle_filled(dots.center() + vec2(dx, 0.0), 1.5, c);
        }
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

/// One grid item: drawn, clicked, dragged, resized by its corner, right-clicked to edit or hide.
#[allow(clippy::too_many_arguments)]
fn item(ui: &mut Ui, cx: &Ctx, st: &mut HubState, b: usize, p: &Placed, rect: Rect, thing: Thing, moving: bool, acts: &mut Vec<Act>) {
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
            st.drag = Some(GridDrag { id: p.id.clone(), kind: p.kind, from: Some(b), grab: ptr - rect.min, resize: true, start: ptr, size, rect_size: rect.size() });
        }
        if resp.drag_started()
            && st.drag.is_none()
            && let Some(ptr) = resp.interact_pointer_pos()
        {
            st.drag = Some(GridDrag { id: p.id.clone(), kind: p.kind, from: Some(b), grab: ptr - rect.min, resize: false, start: ptr, size: (p.w, p.h), rect_size: rect.size() });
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
    // right-click: Edit… and Hide for everything (locked too), and Remove for links
    resp.context_menu(|ui| {
        ui.set_min_width(130.0);
        if ui.button("Edit\u{2026}").clicked() {
            acts.push(Act::Edit(p.id.clone()));
            ui.close();
        }
        if ui.button("Hide").on_hover_text("Take it off the hub, into Hidden items at the bottom").clicked() {
            acts.push(Act::Hide(p.id.clone()));
            ui.close();
        }
        if let Thing::Link(k) = thing {
            ui.separator();
            if ui.button(egui::RichText::new("Remove").color(MISSING_WARN)).clicked() {
                acts.push(Act::RemoveLink(k));
                ui.close();
            }
        }
    });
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
                let assets = cx.sh.characters.get(&acc.character_id).and_then(|i| i.assets);
                resp.on_hover_ui(|ui| char_tooltip(ui, &CharView::new(acc, cx.sh, &cx.synced, None), assets));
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
                let portrait = st.portrait(acc.character_id);
                char_tile(ui, p, rect, w, h, &CharView::new(acc, cx.sh, &cx.synced, portrait), hovered, id, st.test);
            }
        }
        Thing::Link(k) => {
            let link = st.links[k].clone();
            let icon = st.link_icon(&link);
            link_tile(ui, p, rect, w, &link, icon.as_ref(), hovered, id, st.test);
        }
        Thing::AddChar => {
            let label = if cx.sh.accounts.is_empty() { "Log in with EVE" } else { "Add character" };
            add_tile(p, rect, w, thing, label, hovered);
        }
        Thing::AddLink => add_tile(p, rect, w, thing, "Add link", hovered),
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

/// What a character tile shows: who they are, how they synced, and their training and worth.
struct CharView<'a> {
    acc: &'a esi::Account,
    state: CharState,
    status: &'a str,
    portrait: Option<TextureHandle>,
    /// The skill in training: its name, how far along, and the time left. None if nothing is.
    skill: Option<(String, f32, String)>,
    /// Their queue has synced (so no `skill` means nothing is training).
    queue_known: bool,
    worth: Option<f64>,
    wallet: Option<f64>,
    sp: Option<u64>,
}

impl<'a> CharView<'a> {
    fn new(acc: &'a esi::Account, sh: &Shared, synced: &'a str, portrait: Option<TextureHandle>) -> Self {
        let state = char_state(acc);
        let status = match state {
            CharState::Lapsed => "Log in again",
            CharState::Outdated => "Outdated scope",
            CharState::Ok => synced,
        };
        let info = sh.characters.get(&acc.character_id);
        let training = info.and_then(|i| i.training(esi::now_unix()));
        let skill = match training {
            Some(Training::Skill { skill_id, level, done, left }) => Some((skill_label(&sh.skill_types, skill_id, level), done, time_left(left))),
            _ => None,
        };
        Self {
            acc,
            state,
            status,
            portrait,
            skill,
            queue_known: training.is_some(),
            worth: info.and_then(|i| i.net_worth()),
            wallet: info.and_then(|i| i.wallet),
            sp: sh.skills.get(&acc.character_id).map(|s| s.total_sp).filter(|n| *n > 0),
        }
    }

    /// The line under the name when there's no skill to show.
    fn line(&self) -> (&str, Color32) {
        match self.state {
            CharState::Lapsed => (self.status, MISSING_WARN),
            _ if self.queue_known => ("Not training", MISSING_WARN),
            CharState::Outdated => (self.status, GOLD_PALE),
            CharState::Ok => (self.status, MUTED),
        }
    }
}

/// A figure or a dash if it hasn't synced.
fn or_dash(n: Option<f64>) -> String {
    n.map_or("\u{2013}".to_string(), isk)
}

#[allow(clippy::too_many_arguments)]
fn char_tile(ui: &Ui, p: &egui::Painter, rect: Rect, w: u16, h: u16, v: &CharView, hovered: bool, id: egui::Id, test: bool) {
    let state = v.state;
    let flagged = state != CharState::Ok;
    let border = match state {
        _ if flagged && hovered => GOLD_PALE,
        CharState::Lapsed => MISSING_WARN,
        _ => SLOT_BORDER,
    };
    shape(p, rect, 8.0, CUT_SMALL, SLOT, Stroke::new(1.2, border));
    let size = if w == 1 { 60.0 } else if h >= 2 { 80.0 } else { 72.0 };
    let centre = if w == 1 {
        pos2(rect.center().x, rect.top() + 12.0 + size / 2.0)
    } else if h >= 2 {
        pos2(rect.left() + 16.0 + size / 2.0, rect.top() + 16.0 + size / 2.0)
    } else {
        pos2(rect.left() + 16.0 + size / 2.0, rect.center().y)
    };
    let av = Rect::from_center_size(centre, Vec2::splat(size));
    paint_avatar(p, av, &v.acc.name, v.portrait.as_ref());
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
    if v.skill.is_some() && !test {
        // the time left ticks down
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(30));
    }
    if w == 1 {
        // the name under the portrait: centred, or sliding on hover if it's too long
        let area = Rect::from_min_max(pos2(rect.left() + 8.0, av.bottom() + 6.0), pos2(rect.right() - 8.0, rect.bottom() - 10.0));
        let g = p.layout_no_wrap(v.acc.name.clone(), font_bold(12.0), TEXT);
        if g.size().x <= area.width() {
            p.galley(area.center() - g.size() / 2.0, g, TEXT);
        } else {
            marquee(ui, p, area, &v.acc.name, font_bold(12.0), TEXT, SLOT, hovered, id, test);
        }
        return;
    }
    let tx = av.right() + 14.0;
    let right = rect.right() - 16.0;
    if h >= 2 {
        let name_area = Rect::from_min_max(pos2(tx, av.center().y - 21.0), pos2(right, av.center().y - 1.0));
        marquee(ui, p, name_area, &v.acc.name, font_bold(16.0), TEXT, SLOT, hovered, id, test);
        let status_color = match state {
            CharState::Lapsed => MISSING_WARN,
            CharState::Outdated => GOLD_PALE,
            CharState::Ok => MUTED,
        };
        p.text(pos2(tx, av.center().y + 3.0), Align2::LEFT_TOP, v.status, font(12.0), status_color);
        let left = rect.left() + 16.0;
        if flagged {
            // what's wrong, in place of the figures
            let mut y = av.bottom() + 12.0;
            let mut line = |text: &str, color: Color32, bold: bool| {
                let g = p.layout(text.to_string(), if bold { font_bold(12.0) } else { font(12.0) }, color, right - left);
                let gh = g.size().y;
                if y + gh < rect.bottom() - 8.0 {
                    p.galley(pos2(left, y), g, color);
                }
                y += gh + 2.0;
            };
            if state == CharState::Lapsed {
                line("Nothing syncs for this character until it logs in again.", MISSING_WARN, false);
            } else {
                line("Needs permission to:", MUTED, false);
                for scope in &v.acc.missing_scopes {
                    line(esi::scope_use(scope).0, GOLD_PALE, true);
                }
            }
            line("Click to log in again.", MUTED, false);
            return;
        }
        let rule = rect.bottom() - 70.0;
        training_lines(p, left, right, (av.bottom() + rule) / 2.0, v);
        p.hline(left..=right, rule, Stroke::new(1.0, BORDER));
        let half = (right - left + 14.0) / 2.0;
        money(p, pos2(left, rule + 10.0), "Net worth (est.)", or_dash(v.worth), GOLD_PALE);
        money(p, pos2(left + half, rule + 10.0), "Total SP", or_dash(v.sp.map(|n| n as f64)), TEXT);
        return;
    }
    // one row: name and training, and money beside them when it's three wide
    let mut text_right = right;
    if w >= 3 {
        let mx = rect.right() - 18.0 - 112.0;
        text_right = mx - 30.0;
        p.vline(mx - 15.0, (rect.center().y - 31.0)..=(rect.center().y + 31.0), Stroke::new(1.0, BORDER));
        let y = rect.center().y - 29.0;
        money(p, pos2(mx, y), "Net worth (est.)", or_dash(v.worth), GOLD_PALE);
        p.text(pos2(mx, y + 43.0), Align2::LEFT_TOP, format!("Wallet {}", or_dash(v.wallet)), font(12.0), MUTED);
    }
    let name_area = Rect::from_min_max(pos2(tx, av.center().y - 28.0), pos2(text_right, av.center().y - 9.0));
    marquee(ui, p, name_area, &v.acc.name, font_bold(14.0), TEXT, SLOT, hovered, id, test);
    training_lines(p, tx, text_right, av.center().y + 11.0, v);
}

/// The skill in training with its time left, over a progress bar, centred on `y`. Or what's
/// there instead: nothing training, or how they synced.
fn training_lines(p: &egui::Painter, left: f32, right: f32, y: f32, v: &CharView) {
    let Some((name, done, time)) = v.skill.as_ref().filter(|_| v.state != CharState::Lapsed) else {
        let (text, color) = v.line();
        p.text(pos2(left, y - 6.0), Align2::LEFT_CENTER, text, font(12.0), color);
        return;
    };
    let t = p.text(pos2(right, y - 6.0), Align2::RIGHT_CENTER, time, font(12.0), MUTED);
    // a long name is shortened before its level: "Advanced Indus\u{2026} IV"
    let (skill, level) = name.rsplit_once(' ').unwrap_or((name, ""));
    let level = format!(" {level}");
    let level_w = p.layout_no_wrap(level.clone(), font(12.0), TEXT).size().x;
    let name = elide(p, skill, font(12.0), t.left() - 8.0 - left - level_w) + &level;
    p.text(pos2(left, y - 6.0), Align2::LEFT_CENTER, name, font(12.0), TEXT);
    let bar = Rect::from_min_max(pos2(left, y + 6.0), pos2(right, y + 10.0));
    p.rect_filled(bar, 0.0, BORDER);
    p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * done, bar.height())), 0.0, GOLD);
}

/// A small label over a big figure.
fn money(p: &egui::Painter, at: Pos2, label: &str, figure: String, color: Color32) {
    p.text(at, Align2::LEFT_TOP, label, font(12.0), MUTED);
    p.text(at + vec2(0.0, 17.0), Align2::LEFT_TOP, figure, font_bold(20.0), color);
}

/// A character's portrait, or their initials until it loads.
fn paint_avatar(p: &egui::Painter, av: Rect, name: &str, portrait: Option<&TextureHandle>) {
    let size = av.width();
    if let Some(t) = portrait {
        shape_image(p, av, size / 2.0, size * 0.18, t.id());
        // softens the cut edge
        shape_stroke(p, av, size / 2.0, size * 0.18, Stroke::new(1.0, SLOT_BORDER));
        return;
    }
    let initials: String = name.split_whitespace().take(2).filter_map(|w| w.chars().next()).collect();
    shape_fill(p, av, size / 2.0, size * 0.18, SLOT_LIT);
    p.text(av.center(), Align2::CENTER_CENTER, initials.to_uppercase(), font_bold(size * 0.36), GOLD_PALE);
}

/// The tile's hover: the full name, then training and worth, how it syncs, or what's wrong.
fn char_tooltip(ui: &mut Ui, v: &CharView, assets: Option<f64>) {
    ui.set_max_width(320.0);
    let (a, synced) = (v.acc, v.status);
    ui.label(egui::RichText::new(&a.name).font(font_bold(12.5)).color(TEXT));
    let small = |ui: &mut Ui, text: &str, color: Color32| {
        ui.label(egui::RichText::new(text).font(font(12.0)).color(color));
    };
    if v.state != CharState::Lapsed {
        match &v.skill {
            Some((name, done, time)) => small(ui, &format!("Training {name} \u{b7} {:.0}% \u{b7} {time} left", (done * 100.0).floor()), TEXT),
            None if v.queue_known => small(ui, "Not training: the skill queue is empty or paused", MISSING_WARN),
            None => {}
        }
        if let (Some(worth), Some(wallet), Some(assets)) = (v.worth, v.wallet, assets) {
            small(ui, &format!("Net worth about {} ISK: wallet {}, assets {}", isk(worth), isk(wallet), isk(assets)), GOLD_PALE);
            small(ui, "Assets are at EVE's average prices. Blueprints, market orders and contracts aren't counted.", MUTED);
        }
        ui.add_space(2.0);
    }
    match v.state {
        CharState::Lapsed => {
            small(ui, "Login has lapsed, so nothing syncs for this character.", MISSING_WARN);
            small(ui, "Click to log in again.", MUTED);
        }
        CharState::Outdated => {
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
        CharState::Ok => small(ui, synced, MUTED),
    }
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
    /// When you chose a picture of your own for it (part of its file's name), or 0 for the site's icon.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub image: i64,
}

impl Link {
    /// Its own picture's file in the icons folder, without the ".png".
    fn picture(&self) -> Option<String> {
        (self.image != 0).then(|| format!("link_{}_{}", self.id, self.image))
    }
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

fn yes() -> bool {
    true
}

pub struct HubState {
    links: Vec<Link>,
    /// Website icons (fetched once, cached in the icons folder; the arrow shows until then).
    icons: Icons,
    /// The Add link window.
    dialog: Option<LinkFields>,
    /// The Edit window.
    edit: Option<EditDialog>,
    /// Where everything sits on the hub.
    layout: Layout,
    /// The item being dragged or resized.
    drag: Option<GridDrag>,
    /// Columns on screen last frame (for the columns box in Preferences).
    shown_cols: u16,
    /// The hidden-items drawer; always closed when Tetherworks starts.
    tray_open: bool,
    /// When it was opened, while it slides up.
    tray_slide: Option<f64>,
    /// A hidden item picked in the Hub menu, to put back when the grid is next laid out.
    place: Option<String>,
    test: bool,
}

/// The boxes for a link, in the Add link window and a link's Edit window.
struct LinkFields {
    title: String,
    url: String,
    gold: bool,
    focus: bool,
    picture: Picture,
    /// Why the last file chosen couldn't be used.
    problem: Option<String>,
}

/// The picture a link will have once it's saved.
enum Picture {
    /// The site's own icon.
    Site,
    /// The one it already has (its `Link::image`).
    Kept(i64),
    /// One just chosen: the file to save, and how it looks in gold and in its own colours.
    New { png: Vec<u8>, gold: TextureHandle, colour: TextureHandle },
}

/// Deletes a link's own picture, if it has one.
fn delete_picture(sh: &Shared, link: &Link) {
    if let Some(f) = link.picture() {
        let _ = std::fs::remove_file(sh.dir.join("icons").join(format!("{f}.png")));
    }
}

/// An item's Edit window: nothing changes until Save.
struct EditDialog {
    id: String,
    size: (u16, u16),
    hide: bool,
    /// Links only.
    link: Option<LinkFields>,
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
        let mut links = saved.unwrap_or_else(|| vec![Link { id: 1, title: "Janice".into(), url: "https://janice.e-351.com".into(), gold: true, image: 0 }]);
        let given = give_ids(&mut links);
        let dir = sh.dir.join("icons");
        for l in &mut links {
            // its picture was deleted from the icons folder: back to the site's icon
            if l.picture().is_some_and(|f| !dir.join(format!("{f}.png")).exists()) {
                l.image = 0;
            }
        }
        let layout = sh.settings.get::<Layout>("hub_layout").unwrap_or_default();
        let mut state = Self { links, icons: Icons::new(sh.dir.join("icons"), sh.ctx.clone()), dialog: None, edit: None, layout, drag: None, shown_cols: 1, tray_open: false, tray_slide: None, place: None, test: sh.test };
        if (first_run || given) && !sh.test {
            state.save_links(sh);
        }
        if sh.test {
            // screenshots: BPO_TEST_TRAY opens the tray (BPO_TEST_EDIT is in `board`)
            state.tray_open = std::env::var_os("BPO_TEST_TRAY").is_some();
        }
        state
    }

    /// A character's portrait, once it has loaded.
    fn portrait(&mut self, character_id: u64) -> Option<TextureHandle> {
        if self.test { None } else { self.icons.portrait(character_id).cloned() }
    }

    /// A link's icon: the picture you chose, or the site's own.
    fn link_icon(&mut self, link: &Link) -> Option<TextureHandle> {
        match link.picture() {
            Some(file) => self.icons.picture(&file, link.gold).cloned(),
            None if self.test => None,
            None => self.icons.site(&link.url, link.gold).cloned(),
        }
    }

    fn remove_link(&mut self, sh: &mut Shared, k: usize) {
        if k < self.links.len() {
            let link = self.links.remove(k);
            delete_picture(sh, &link);
            self.save_links(sh);
        }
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

    /// Opens the Edit window for item `id`, filled in as it is now.
    fn open_edit(&mut self, id: String, things: &[(String, Kind, Thing)]) {
        let Some(size) = self.layout.items.get(&id).map(|s| (s.w, s.h)) else { return };
        let link = things.iter().find(|t| t.0 == id).and_then(|t| if let Thing::Link(k) = t.2 { self.links.get(k) } else { None });
        let link = link.map(|l| LinkFields::new(Some(l)));
        self.edit = Some(EditDialog { size, hide: self.layout.is_hidden(&id), link, id });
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

    /// Everything back where it started, hidden items included.
    pub fn reset_layout(&mut self, sh: &mut Shared) {
        self.layout = Layout::default();
        self.drag = None;
        self.tray_open = false;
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
    let right = ir.right().max(paint_site_icon(ui, p, ir, icon));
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

/// A website's icon in the square `ir`, or an arrow until there is one. Returns its right edge,
/// which can be a little past `ir`.
fn paint_site_icon(ui: &Ui, p: &egui::Painter, ir: Rect, icon: Option<&TextureHandle>) -> f32 {
    match icon {
        Some(t) => {
            let r = crisp_rect(ir.center(), ir.width(), t.size(), ui.ctx().pixels_per_point());
            p.image(t.id(), r, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
            r.right()
        }
        None => {
            p.text(ir.center(), Align2::CENTER_CENTER, "\u{2197}", font_bold(ir.width() * 0.8), GOLD);
            ir.right()
        }
    }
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

/// Add character / Add link: an outline with its icon, and the label under it at one cell wide,
/// or beside it.
fn add_tile(p: &egui::Painter, rect: Rect, w: u16, thing: Thing, label: &str, hovered: bool) {
    shape_stroke(p, rect, 8.0, CUT_SMALL, Stroke::new(1.2, if hovered { GOLD_PALE } else { BORDER }));
    let color = if hovered { TEXT } else { MUTED };
    let g = p.layout_no_wrap(label.to_string(), font_bold(if w == 1 { 12.0 } else { 12.5 }), color);
    if w == 1 {
        // the name lines up with the ones on character tiles
        let icon = Rect::from_center_size(pos2(rect.center().x, rect.top() + 42.0), Vec2::splat(46.0));
        paint_add_icon(p, icon, thing, color);
        p.galley(pos2(rect.center().x, rect.top() + 89.0) - g.size() / 2.0, g, color);
    } else {
        let left = rect.center().x - (34.0 + 12.0 + g.size().x) / 2.0;
        paint_add_icon(p, Rect::from_center_size(pos2(left + 17.0, rect.center().y), Vec2::splat(34.0)), thing, color);
        p.galley(pos2(left + 46.0, rect.center().y - g.size().y / 2.0), g, color);
    }
}

/// A person, or two links of a chain, with a small plus at the top right. Designed on a 48-unit
/// square, like the tools' icons.
fn paint_add_icon(p: &egui::Painter, r: Rect, thing: Thing, color: Color32) {
    let k = r.width() / 48.0;
    let at = |x: f32, y: f32| r.min + vec2(x * k, y * k);
    let line = Stroke::new((2.4 * k).max(1.4), color);
    let arc = |c: Pos2, rx: f32, ry: f32, from: f32, to: f32| -> Vec<Pos2> {
        (0..=24).map(|i| (from + (to - from) * i as f32 / 24.0).to_radians()).map(|a| c + vec2(rx * a.cos(), ry * a.sin()) * k).collect()
    };
    if thing == Thing::AddLink {
        // two open loops and the bar joining them, on a diagonal
        let turn = |pts: Vec<Pos2>| -> Vec<Pos2> {
            let (c, h) = (at(20.0, 28.0), std::f32::consts::FRAC_1_SQRT_2);
            pts.into_iter().map(|q| c + vec2((q.x + q.y) * h, (q.y - q.x) * h)).collect()
        };
        for side in [-1.0, 1.0] {
            let mut pts = vec![pos2(side * 4.0 * k, -7.0 * k)];
            pts.extend(arc(pos2(side * 11.0 * k, 0.0), side * 7.0, 7.0, -90.0, 90.0));
            pts.push(pos2(side * 4.0 * k, 7.0 * k));
            p.line(turn(pts), line);
        }
        p.line(turn(vec![pos2(-7.0 * k, 0.0), pos2(7.0 * k, 0.0)]), line);
    } else {
        p.line(arc(at(20.0, 17.0), 8.0, 8.0, 0.0, 360.0), line);
        let mut body = arc(at(20.0, 43.0), 15.0, 13.0, 180.0, 360.0);
        body.push(body[0]);
        p.line(body, line);
    }
    p.line_segment([at(35.0, 10.0), at(45.0, 10.0)], line);
    p.line_segment([at(40.0, 5.0), at(40.0, 15.0)], line);
}

fn add_chip_w(ui: &mut Ui, label: &str, w: f32, h: f32) -> egui::Response {
    let g = ui.painter().layout_no_wrap(label.to_string(), font_bold(12.5), MUTED);
    let (rect, resp) = ui.allocate_exact_size(vec2(w.max(g.size().x + 28.0), h), Sense::click());
    let color = if resp.hovered() { GOLD_PALE } else { BORDER };
    shape_stroke(ui.painter(), rect, 8.0, CUT_SMALL, Stroke::new(1.2, color));
    ui.painter().galley(rect.center() - g.size() / 2.0, g, if resp.hovered() { TEXT } else { MUTED });
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

// ------------------------------------------------------------------ hidden items
/// The Hub menu in the menu bar: put hidden items back without the tray.
pub fn menu(ui: &mut Ui, sh: &Shared, tools: &[Box<dyn Tool>], st: &mut HubState) {
    let hidden = hidden_things(sh, tools, st);
    let small = |t: &str, c: Color32| egui::RichText::new(t).font(font(12.0)).color(c);
    if hidden.is_empty() {
        ui.add_enabled(false, egui::Button::new("Hidden items (0)"));
        ui.label(small("Nothing is hidden", MUTED));
        return;
    }
    ui.menu_button(format!("Hidden items ({})", hidden.len()), |ui| {
        ui.set_width(300.0);
        let locked = st.layout.locked;
        if locked {
            ui.label(small("Unlock layout to place", GOLD_PALE));
        } else {
            ui.label(small("Click to place in the first free cell", MUTED));
        }
        egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0; // no gaps between rows to miss a click in
            for (id, thing) in hidden {
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), if locked { Sense::hover() } else { Sense::click() });
                let mut p = ui.painter().clone();
                if locked {
                    p.multiply_opacity(0.45);
                } else if resp.hovered() {
                    p.rect_filled(rect, frame_radius(5), SLOT_LIT);
                }
                let icon = Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), Vec2::splat(24.0));
                paint_mini(ui, &p, sh, tools, st, thing, icon);
                let (name, kind) = describe(sh, tools, &st.links, thing);
                let k = p.layout_no_wrap(kind.to_string(), font(11.0), MUTED);
                let kx = rect.right() - 10.0 - k.size().x;
                p.galley(pos2(kx, rect.center().y - k.size().y / 2.0), k, MUTED);
                let name = elide(&p, &name, font(13.0), kx - 14.0 - icon.right() - 10.0);
                p.text(pos2(icon.right() + 10.0, rect.center().y), Align2::LEFT_CENTER, name, font(13.0), TEXT);
                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    st.place = Some(id);
                    ui.close();
                }
            }
        });
    });
}

/// What's hidden, in hub order.
fn hidden_things(sh: &Shared, tools: &[Box<dyn Tool>], st: &HubState) -> Vec<(String, Thing)> {
    things(sh, tools, &st.links).into_iter().filter(|(id, ..)| st.layout.is_hidden(id)).map(|(id, _, t)| (id, t)).collect()
}

/// The tray of hidden items, docked to the bottom of the window over the hub: a tab, and when
/// it's open a drawer of chips to drag back onto the grid. Gone when nothing is hidden.
fn tray(ctx: &egui::Context, sh: &Shared, tools: &[Box<dyn Tool>], st: &mut HubState) {
    let hidden = hidden_things(sh, tools, st);
    if hidden.is_empty() {
        st.tray_open = false;
        st.tray_slide = None;
        return;
    }
    let screen = ctx.content_rect();
    // it slides up when it opens, and only then
    let mut drop = 0.0;
    if let Some(start) = st.tray_slide {
        let t = ((ctx.input(|i| i.time) - start) / TRAY_SLIDE_SECS).clamp(0.0, 1.0) as f32;
        if t < 1.0 && st.tray_open {
            drop = (1.0 - t).powi(3) * TRAY_DRAWER;
            ctx.request_repaint();
        } else {
            st.tray_slide = None;
        }
    }
    let open = st.tray_open;
    // on whole pixels, so the tab and drawer meet cleanly
    let ppp = ctx.pixels_per_point();
    let top = if open { ((screen.bottom() - TRAY_DRAWER + drop) * ppp).round() / ppp } else { screen.bottom() };
    let tab = Rect::from_min_size(pos2(screen.right() - TRAY_TAB_RIGHT - TRAY_TAB.x, top - TRAY_TAB.y), TRAY_TAB);
    let area = |name: &'static str, at: Pos2| {
        // Middle: over the hub, under menus and dialogs
        egui::Area::new(egui::Id::unique(name)).order(egui::Order::Middle).fixed_pos(at).constrain(false).fade_in(false).movable(false)
    };

    if open {
        let rect = Rect::from_min_max(pos2(screen.left(), top), pos2(screen.right(), top + TRAY_DRAWER));
        area("hub_tray", rect.min).show(ctx, |ui| {
            ui.allocate_rect(rect, Sense::hover());
            let p = ui.painter();
            p.rect_filled(rect, 0.0, TRAY_FILL);
            let line = Stroke::new(1.0, BORDER);
            p.hline(rect.left()..=tab.left(), rect.top() + 0.5, line);
            p.hline(tab.right()..=rect.right(), rect.top() + 0.5, line);
            let (hint, color) = if st.layout.locked { ("Unlock layout to place", GOLD_PALE) } else { ("Drag onto the hub to place", MUTED) };
            let hint = p.text(pos2(rect.right() - TRAY_TAB_RIGHT, rect.center().y), Align2::RIGHT_CENTER, hint, font(12.0), color);
            let chips = Rect::from_min_max(pos2(rect.left() + 26.0, rect.top() + 18.0), pos2(hint.left() - 20.0, rect.bottom() - 6.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(chips), |ui| {
                ui.style_mut().always_scroll_the_only_direction = true; // the wheel moves it sideways
                ui.spacing_mut().item_spacing.x = 10.0;
                egui::ScrollArea::horizontal().auto_shrink(false).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (id, thing) in &hidden {
                            chip(ui, sh, tools, st, id, *thing);
                        }
                    });
                });
            });
        });
    }

    area("hub_tray_tab", tab.min).show(ctx, |ui| {
        let resp = ui.allocate_rect(tab, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let p = ui.painter();
        let cut = 8.0;
        let (l, r, t, b) = (tab.left() + 0.6, tab.right() - 0.6, tab.top() + 0.6, tab.bottom());
        // open along the bottom, where it meets the drawer or the window's edge
        let edge = vec![pos2(l, b), pos2(l, t + cut), pos2(l + cut, t), pos2(r - cut, t), pos2(r, t + cut), pos2(r, b)];
        p.add(egui::Shape::convex_polygon(edge.clone(), if open { TRAY_FILL } else { CHARCOAL }, Stroke::NONE));
        p.line(edge, Stroke::new(1.2, pale_gold_a(115)));
        let color = if resp.hovered() { TEXT } else { MUTED };
        let label = p.layout_no_wrap("HIDDEN ITEMS".to_string(), font_bold(11.0), color);
        let count = p.layout_no_wrap(hidden.len().to_string(), font_bold(11.0), GOLD_PALE);
        let pill_w = (count.size().x + 14.0).max(22.0);
        let y = tab.center().y;
        let mut x = tab.center().x - (12.0 + 9.0 + label.size().x + 9.0 + pill_w) / 2.0;
        let dy = if open { 2.5 } else { -2.5 };
        p.line(vec![pos2(x + 1.0, y - dy), pos2(x + 6.0, y + dy), pos2(x + 11.0, y - dy)], Stroke::new(2.0, color));
        x += 21.0;
        let lw = label.size().x;
        p.galley(pos2(x, y - label.size().y / 2.0), label, color);
        x += lw + 9.0;
        let pill = Rect::from_min_size(pos2(x, y - 9.0), vec2(pill_w, 18.0));
        p.rect(pill, 9.0, SLOT_LIT, Stroke::new(1.0, SLOT_BORDER), egui::StrokeKind::Inside);
        p.galley(pill.center() - count.size() / 2.0, count, GOLD_PALE);
        if resp.clicked() {
            st.tray_open = !open;
            st.tray_slide = (st.tray_open && animations() && !st.test).then(|| ui.input(|i| i.time));
            ui.ctx().request_repaint();
        }
    });
}

/// A hidden item in the tray: its icon, name, kind and size, to drag onto the hub.
fn chip(ui: &mut Ui, sh: &Shared, tools: &[Box<dyn Tool>], st: &mut HubState, id: &str, thing: Thing) {
    let locked = st.layout.locked;
    let (name, kind) = describe(sh, tools, &st.links, thing);
    let kind = kind.split(" \u{b7}").next().unwrap_or(kind);
    let (w, h) = st.layout.items.get(id).map(|s| (s.w, s.h)).unwrap_or((2, 1));
    let name = ui.painter().layout_no_wrap(elide(ui.painter(), &name, font_bold(13.0), 220.0), font_bold(13.0), TEXT);
    let sub = ui.painter().layout_no_wrap(format!("{kind} \u{b7} {w}\u{d7}{h}"), font(11.0), MUTED);
    let width = 8.0 + 28.0 + 10.0 + name.size().x.max(sub.size().x) + 14.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, CHIP_H), if locked { Sense::hover() } else { Sense::click_and_drag() });
    let lifted = st.drag.as_ref().is_some_and(|d| d.id == id);
    let hovered = resp.hovered() && !locked && st.drag.is_none();
    let mut p = ui.painter().clone();
    p.multiply_opacity(if lifted { 0.3 } else if locked { 0.55 } else if hovered { 1.0 } else { 0.8 });
    p.rect_filled(rect, 8.0, SLOT);
    let mut path = Vec::new();
    egui::epaint::tessellator::path::rounded_rectangle(&mut path, egui::epaint::RoundedRect::new(rect.shrink(0.5), 8.0));
    path.push(path[0]);
    p.extend(egui::Shape::dashed_line(&path, Stroke::new(1.0, if hovered { GOLD_PALE } else { SLOT_BORDER }), 4.0, 3.0));
    let icon = Rect::from_center_size(pos2(rect.left() + 22.0, rect.center().y), Vec2::splat(28.0));
    paint_mini(ui, &p, sh, tools, st, thing, icon);
    let x = icon.right() + 10.0;
    let y = rect.center().y - (name.size().y + sub.size().y) / 2.0;
    let sub_y = y + name.size().y;
    p.galley(pos2(x, y), name, TEXT);
    p.galley(pos2(x, sub_y), sub, MUTED);
    if locked {
        resp.on_hover_cursor(CursorIcon::NotAllowed).on_hover_text("Unlock layout to place");
        return;
    }
    if resp.drag_started()
        && st.drag.is_none()
        && let Some(start) = resp.interact_pointer_pos()
    {
        let kind = match thing {
            Thing::Tool(_) | Thing::Planned(_) => Kind::Tool,
            Thing::Char(_) => Kind::Character,
            Thing::Link(_) => Kind::Link,
            Thing::AddChar | Thing::AddLink => Kind::Add,
        };
        st.drag = Some(GridDrag { id: id.to_string(), kind, from: None, grab: Vec2::ZERO, resize: false, start, size: (w, h), rect_size: rect.size() });
        ui.ctx().request_repaint();
    }
    resp.on_hover_cursor(CursorIcon::Grab);
}

// ------------------------------------------------------------------ add and edit windows
impl LinkFields {
    /// A link's own values, or empty for a new one.
    fn new(link: Option<&Link>) -> Self {
        match link {
            Some(l) => Self { title: l.title.clone(), url: l.url.clone(), gold: l.gold, focus: true, picture: if l.image == 0 { Picture::Site } else { Picture::Kept(l.image) }, problem: None },
            None => Self { title: String::new(), url: String::new(), gold: true, focus: true, picture: Picture::Site, problem: None },
        }
    }

    fn ok(&self) -> bool {
        !self.title.trim().is_empty() && valid_url(&self.url)
    }

    /// The link to save, writing its new picture if one was chosen. `old`: the link as it was.
    fn link(&self, sh: &Shared, id: u64, old: Option<&Link>) -> Link {
        let mut link = Link { id, title: self.title.trim().to_string(), url: normalise_url(&self.url), gold: self.gold, image: 0 };
        match &self.picture {
            Picture::Site => {}
            Picture::Kept(image) => link.image = *image,
            Picture::New { png, .. } => {
                link.image = esi::now_unix();
                let dir = sh.dir.join("icons");
                let _ = std::fs::create_dir_all(&dir);
                let file = link.picture().unwrap_or_default();
                if std::fs::write(dir.join(format!("{file}.png")), png).is_err() {
                    link.image = old.map_or(0, |o| o.image); // the disk said no: keep what it had
                }
            }
        }
        if let Some(old) = old
            && old.image != link.image
        {
            delete_picture(sh, old);
        }
        link
    }

    /// Asks for a picture and reads it.
    fn choose(&mut self, ctx: &egui::Context) {
        // BPO_TEST_IMAGE stands in for the file window in automated runs
        let path = match std::env::var_os("BPO_TEST_IMAGE") {
            Some(p) => Some(p.into()),
            None => rfd::FileDialog::new().set_title("Choose an image").add_filter("Images", &["png", "jpg", "jpeg", "ico", "bmp"]).pick_file(),
        };
        let Some(path) = path else { return };
        match read_picture(&path) {
            Ok((png, img)) => {
                let filter = if img.size[0].max(img.size[1]) < 48 { egui::TextureOptions::NEAREST } else { egui::TextureOptions::LINEAR };
                let gold = ctx.load_texture("link_new_gold", gold_silhouette(img.clone()), filter);
                let colour = ctx.load_texture("link_new_colour", img, filter);
                self.picture = Picture::New { png, gold, colour };
                self.problem = None;
            }
            Err(e) => self.problem = Some(e),
        }
        ctx.request_repaint();
    }

    /// Title, Link ("https://" is added if it's left off) and the icon tick. Returns true when
    /// Enter is pressed in a box and it's good to save. `current`: the icon it has now.
    fn ui(&mut self, ui: &mut Ui, current: impl FnOnce(&Self) -> Option<TextureHandle>) -> bool {
        ui.label(egui::RichText::new("Title").color(MUTED).font(font(12.0)));
        let t = ui.add(egui::TextEdit::singleline(&mut self.title).hint_text("e.g. Janice").desired_width(f32::INFINITY));
        if self.focus {
            t.request_focus();
            self.focus = false;
        }
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Link").color(MUTED).font(font(12.0)));
        let u = ui.add(egui::TextEdit::singleline(&mut self.url).hint_text("e.g. https://janice.e-351.com").desired_width(f32::INFINITY));
        let bad = !self.url.trim().is_empty() && !valid_url(&self.url);
        ui.label(egui::RichText::new(if bad { "That doesn't look like a web address." } else { " " }).color(MISSING_WARN).font(font(11.5)));
        ui.label(egui::RichText::new("Icon").color(MUTED).font(font(12.0)));
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
            shape(ui.painter(), r, 6.0, CUT_SMALL, SLOT, Stroke::new(1.0, SLOT_BORDER));
            let icon = match &self.picture {
                Picture::New { gold, colour, .. } => Some(if self.gold { gold } else { colour }.clone()),
                _ => current(self),
            };
            paint_site_icon(ui, ui.painter(), r.shrink(7.0), icon.as_ref());
            if shaped_button(ui, "Choose image\u{2026}", false, 28.0).on_hover_text("Use a picture from your computer: PNG, JPG, ICO or BMP").clicked() {
                self.choose(ui.ctx());
            }
            if !matches!(self.picture, Picture::Site) && shaped_button(ui, "Use the site's icon", false, 28.0).clicked() {
                self.picture = Picture::Site;
                self.problem = None;
            }
        });
        if let Some(problem) = &self.problem {
            ui.label(egui::RichText::new(problem).color(MISSING_WARN).font(font(11.5)));
        }
        ui.checkbox(&mut self.gold, "Show the icon in Solus Gold").on_hover_text("Untick to show the icon in its own colours");
        self.ok() && (t.lost_focus() || u.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter))
    }
}

/// Add a link.
fn link_dialog(ctx: &egui::Context, sh: &mut Shared, st: &mut HubState) {
    let next_id = st.next_link_id();
    let Some(d) = &mut st.dialog else { return };
    let mut done: Option<bool> = None; // Some(true) = save
    let r = egui::Modal::new(egui::Id::unique("hub_link_dialog")).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.label(egui::RichText::new("Add link").font(font_bold(16.0)));
        ui.label(egui::RichText::new("A button on the hub that opens a website in your browser.").color(MUTED).font(font(12.0)));
        ui.add_space(8.0);
        if d.ui(ui, |_| None) {
            done = Some(true);
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.add_enabled_ui(d.ok(), |ui| shaped_button(ui, "Add", true, 28.0)).inner.clicked() {
                done = Some(true);
            }
            if shaped_button(ui, "Cancel", false, 28.0).clicked() {
                done = Some(false);
            }
        });
    });
    if r.should_close() && done.is_none() {
        done = Some(false);
    }
    if done == Some(true) {
        let link = d.link(sh, next_id, None);
        st.links.push(link);
        st.save_links(sh);
    }
    if done.is_some() {
        st.dialog = None;
    }
}

/// What the Edit window's buttons do.
enum EditDone {
    Save,
    Cancel,
    Remove,
}

/// Edit any hub item: its size, whether it's on the hub, and for links what they are.
fn edit_dialog(ctx: &egui::Context, sh: &mut Shared, tools: &[Box<dyn Tool>], st: &mut HubState) {
    let Some(mut d) = st.edit.take() else { return };
    let all = things(sh, tools, &st.links);
    // it may have gone while the window was open (a character removed)
    let Some(&(_, kind, thing)) = all.iter().find(|t| t.0 == d.id) else { return };
    let ids: Vec<(String, Kind)> = all.iter().map(|(i, k, _)| (i.clone(), *k)).collect();
    let cols = st.shown_cols;
    // where everything is drawn, to know which sizes fit
    let (bands, _) = st.layout.clone().arrange(&ids, cols, false);
    let band = bands.iter().position(|b| b.get(&d.id).is_some());
    let locked = st.layout.locked;
    let now = st.layout.items.get(&d.id).map(|s| (s.w, s.h));
    let (name, kind_name) = describe(sh, tools, &st.links, thing);
    let small = |t: &str, c: Color32| egui::RichText::new(t).font(font(12.0)).color(c);
    let mut done: Option<EditDone> = None;

    let r = egui::Modal::new(egui::Id::unique("hub_edit_dialog")).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.horizontal(|ui| {
            let (icon, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
            paint_mini(ui, ui.painter(), sh, tools, st, thing, icon);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                let title = if kind == Kind::Add { format!("Edit \u{201c}{name}\u{201d}") } else { format!("Edit {name}") };
                ui.add(egui::Label::new(egui::RichText::new(title).font(font_bold(16.0))).truncate());
                ui.label(small(kind_name, MUTED));
            });
        });
        ui.add_space(10.0);
        if let Some(link) = &mut d.link {
            let saved = if let Thing::Link(k) = thing { st.links.get(k).cloned() } else { None };
            let icon = |f: &LinkFields| {
                // from the saved address, so half-typed ones aren't looked up
                let image = if let Picture::Kept(i) = f.picture { i } else { 0 };
                st.link_icon(&Link { gold: f.gold, image, ..saved.clone()? })
            };
            if link.ui(ui, icon) {
                done = Some(EditDone::Save);
            }
            ui.add_space(8.0);
        }
        ui.label(small("Size", MUTED));
        ui.horizontal(|ui| {
            for &(w, h) in kind.sizes() {
                let fits = now == Some((w, h)) || band.is_some_and(|b| st.layout.can_resize(&bands, cols, b, &d.id, kind, w, h));
                let b = ui.add_enabled(fits && !locked, egui::Button::new(format!("{w}\u{d7}{h}")).selected(d.size == (w, h)));
                if b.on_disabled_hover_text(if locked { "Unlock layout to resize" } else { "Something is in the way" }).clicked() {
                    d.size = (w, h);
                }
            }
        });
        if locked {
            ui.label(small("Unlock layout to resize.", GOLD_PALE));
        } else {
            ui.label(small("Only sizes that fit where it is now. Move it by dragging on the hub.", MUTED));
        }
        ui.add_space(8.0);
        ui.checkbox(&mut d.hide, "Hide from hub");
        match kind {
            Kind::Character => _ = ui.label(small("Still syncs while hidden.", MUTED)),
            Kind::Tool => _ = ui.label(small("Hiding only affects the hub: other tools can still open it.", MUTED)),
            _ => {}
        }
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if d.link.is_some() && ui.add(egui::Button::new(egui::RichText::new("Remove").color(MISSING_WARN)).min_size(vec2(0.0, 28.0))).clicked() {
                done = Some(EditDone::Remove);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ok = d.link.as_ref().is_none_or(|l| l.ok());
                if ui.add_enabled_ui(ok, |ui| shaped_button(ui, "Save", true, 28.0)).inner.clicked() {
                    done = Some(EditDone::Save);
                }
                if shaped_button(ui, "Cancel", false, 28.0).clicked() {
                    done = Some(EditDone::Cancel);
                }
            });
        });
    });
    if r.should_close() && done.is_none() {
        done = Some(EditDone::Cancel);
    }
    match done {
        None => st.edit = Some(d),
        Some(EditDone::Cancel) => {}
        Some(EditDone::Remove) => {
            if let Thing::Link(k) = thing {
                st.remove_link(sh, k);
            }
        }
        Some(EditDone::Save) => {
            if let (Thing::Link(k), Some(fields)) = (thing, &d.link) {
                st.links[k] = fields.link(sh, st.links[k].id, Some(&st.links[k]));
                st.save_links(sh);
            }
            if let Some(b) = band
                && !locked
                && now != Some(d.size)
                && st.layout.can_resize(&bands, cols, b, &d.id, kind, d.size.0, d.size.1)
            {
                st.layout.resize(&bands, b, &d.id, d.size.0, d.size.1);
            }
            if d.hide {
                st.layout.hide(&d.id);
            }
            st.save_layout(sh);
        }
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
    fn links_with_and_without_a_picture() {
        // saved before pictures: none, and none is written
        let old: Link = serde_json::from_str(r#"{"id":4,"title":"A","url":"https://a.b"}"#).unwrap();
        assert_eq!(old.picture(), None);
        assert!(!serde_json::to_string(&old).unwrap().contains("image"));
        let own = Link { image: 77, ..old };
        assert_eq!(own.picture().as_deref(), Some("link_4_77"));
        assert_eq!(serde_json::from_str::<Link>(&serde_json::to_string(&own).unwrap()).unwrap(), own);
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
    fn dismissing_the_donation_line_sticks() {
        let dir = std::env::temp_dir().join(format!("tetherworks-donate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = Settings::load(&dir);
        assert!(donate_shown(&s), "shown until it's closed");
        s.set(DONATE_DISMISSED, true);
        // Reset hub layout only writes the layout
        s.set("hub_layout", Layout::default());
        s.save();
        assert!(!donate_shown(&Settings::load(&dir)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dragging_near_an_edge_scrolls() {
        assert_eq!(auto_scroll(400.0, 0.0, 800.0), 0.0);
        assert!(auto_scroll(10.0, 0.0, 800.0) > 0.0, "up at the top");
        assert!(auto_scroll(790.0, 0.0, 800.0) < 0.0, "down at the bottom");
        assert_eq!(auto_scroll(840.0, 0.0, 800.0), 0.0, "not over the open drawer");
    }

    #[test]
    fn planned_ids_are_not_built_tools() {
        for p in &PLANNED {
            assert!(!["collection", "industry", "pi", "fleet"].contains(&p.id));
        }
    }
}
