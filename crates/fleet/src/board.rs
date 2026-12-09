//! The Fleets tab: saved fleets and pilots on the left, the fleet board in the middle (a pannable
//! space scene with ships on a grid), and the fleet's output on the right.

use eframe::egui::{self, Align, Align2, Color32, CursorIcon, Layout, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};
use tetherworks_core::dogma::{DogmaData, Pilot};
use tetherworks_core::shared::Shared;
use tetherworks_core::theme::*;
use tetherworks_core::widgets::*;

use crate::fits::Role;
use crate::fleets::{self, Fleet, FleetResult, Kind, Missing, PilotRef, Ship, ShipResult};
use crate::pilots::Hypo;
use crate::{FleetTool, role_colour};

/// A grid cell: room for a ship and its two label lines, so nothing overlaps.
const CW: f32 = 110.0;
const CH: f32 = 120.0;
/// The ship's centre, down from the top of its cell.
const SHIP_Y: f32 = 44.0;
const SIDEBAR_W: f32 = 220.0;
const RIGHT_W: f32 = 290.0;
/// Scenery repeats in tiles this big.
const TILE: Vec2 = vec2(880.0, 840.0);
const RING_R: f32 = 200.0;
const BEAM_REACH: f32 = 240.0;
const CARD_W: f32 = 240.0;
const CARD_WORK_W: f32 = 300.0;
/// Widest a label under a ship may be (its cell is CW).
const LABEL_W: f32 = 102.0;

/// Something being dragged onto or around the board.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Drag {
    Pilot(PilotRef),
    Ship(u64),
}

/// A chip being typed over: (ship, chip key, value).
pub(crate) type Editing = (u64, String, f64);

pub(crate) fn hm(hours: f64) -> String {
    let m = (hours * 60.0).round() as u64;
    if m >= 60 { format!("{}h {:02}m", m / 60, m % 60) } else { format!("{m}m") }
}

fn cell_centre(c: i32, r: i32) -> Vec2 {
    vec2(c as f32 * CW + CW / 2.0, r as f32 * CH + SHIP_Y)
}

/// Glyph outline (points in a 32-unit box, nose up) and the triangles that fill it.
fn glyph(role: Option<Role>) -> (&'static [(f32, f32)], &'static [[usize; 3]]) {
    const CHEVRON: [(f32, f32); 4] = [(0.0, -13.0), (9.5, 11.0), (0.0, 5.5), (-9.5, 11.0)];
    const FREIGHTER: [(f32, f32); 5] = [(0.0, -12.0), (9.0, -3.0), (9.0, 12.0), (-9.0, 12.0), (-9.0, -3.0)];
    const DART: [(f32, f32); 4] = [(0.0, -15.0), (6.0, 11.0), (0.0, 7.0), (-6.0, 11.0)];
    match role {
        Some(Role::Hauler) => (&FREIGHTER, &[[0, 1, 4], [1, 2, 3], [1, 3, 4]]),
        Some(Role::Guard) => (&DART, &[[0, 1, 2], [0, 2, 3]]),
        _ => (&CHEVRON, &[[0, 1, 2], [0, 2, 3]]),
    }
}

fn glyph_size(role: Option<Role>) -> f32 {
    match role {
        Some(Role::Booster) => 50.0,
        Some(Role::Hauler) => 46.0,
        Some(Role::Miner) => 44.0,
        _ => 40.0,
    }
}

fn paint_glyph(p: &egui::Painter, at: Pos2, role: Option<Role>, size: f32, fitted: bool) {
    let (pts, tris) = glyph(role);
    let k = size / 32.0;
    let pts: Vec<Pos2> = pts.iter().map(|(x, y)| at + vec2(*x, *y) * k).collect();
    let col = role.map_or(MUTED, role_colour);
    if !fitted {
        let mut closed = pts.clone();
        closed.push(pts[0]);
        p.extend(Shape::dashed_line(&closed, Stroke::new(1.4, MUTED), 3.0, 3.0));
        return;
    }
    let mut mesh = egui::Mesh::default();
    for &pt in &pts {
        mesh.colored_vertex(pt, col);
    }
    for t in tris {
        mesh.add_triangle(t[0] as u32, t[1] as u32, t[2] as u32);
    }
    p.add(mesh);
    p.add(Shape::closed_line(pts, Stroke::new(1.4, col.gamma_multiply(1.15))));
}

/// A deterministic random stream for scenery.
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        ((self.0 >> 8) & 0xFFFF) as f32 / 65_535.0
    }
}

/// Asteroids in one tile: (centre in the tile, radius).
const ROCKS: [(f32, f32, f32); 12] = [
    (220.0, 130.0, 40.0),
    (700.0, 140.0, 36.0),
    (490.0, 720.0, 34.0),
    (100.0, 420.0, 30.0),
    (800.0, 540.0, 38.0),
    (390.0, 60.0, 26.0),
    (50.0, 70.0, 20.0),
    (850.0, 330.0, 16.0),
    (670.0, 800.0, 18.0),
    (50.0, 770.0, 24.0),
    (290.0, 800.0, 13.0),
    (570.0, 35.0, 13.0),
];

impl FleetTool {
    pub(crate) fn fleet_index(&self) -> Option<usize> {
        self.fleet_sel.and_then(|id| self.fleets.iter().position(|f| f.id == id))
    }


    /// The fleet worked out, cached until something that changes the numbers changes.
    fn result(&mut self, d: &DogmaData, sh: &Shared, fi: usize) -> FleetResult {
        let f = &self.fleets[fi];
        let key = format!("{}|{:?}|{:?}", self.fleet_key(sh, f), f.target, self.ship_sel);
        if let Some((k, r)) = &self.cache
            && *k == key
        {
            return r.clone();
        }
        let pilot = pilots(d, sh, &self.hypos);
        let r = fleets::work(d, f, &self.fits, &pilot, self.ship_sel);
        self.cache = Some((key, r.clone()));
        r
    }

    /// Everything about a fleet that changes its numbers (not where its ships sit, nor its target).
    pub(crate) fn fleet_key(&self, sh: &Shared, f: &Fleet) -> String {
        let ships: Vec<_> = f.ships.iter().map(|s| (s.id, s.pilot, s.fit, s.core, &s.holds, &s.bursts_off, &s.overrides, s.crystal, &s.charges)).collect();
        format!(
            "{}|{}|{:?}|{}|{}|{}|{}",
            f.id,
            f.compress,
            ships,
            self.fits_gen,
            self.hypos_gen,
            std::sync::Arc::as_ptr(&sh.skills) as usize,
            std::sync::Arc::as_ptr(&sh.implants) as usize
        )
    }

    pub(crate) fn new_fleet(&mut self) {
        let id = self.fleets.iter().map(|f| f.id).max().unwrap_or(0) + 1;
        self.fleets.push(Fleet::new(id, format!("Fleet {id}")));
        self.fleet_sel = Some(id);
        self.ship_sel = None;
        self.fleets_changed = true;
        self.settings_dirty = true;
    }

    /// Put a pilot on the board at a cell (a character already there moves instead).
    fn place(&mut self, fi: usize, p: PilotRef, c: i32, r: i32) {
        let f = &mut self.fleets[fi];
        if let PilotRef::Character(_) = p
            && let Some(k) = f.ships.iter().position(|s| s.pilot == p)
        {
            let id = f.ships[k].id;
            let (c, r) = f.free_cell(c, r, Some(id));
            f.ships[k].c = c;
            f.ships[k].r = r;
            self.ship_sel = Some(id);
        } else {
            let id = f.ships.iter().map(|s| s.id).max().unwrap_or(0) + 1;
            let (c, r) = f.free_cell(c, r, None);
            f.ships.push(Ship::new(id, p, c, r));
            self.ship_sel = Some(id);
        }
        self.pick = None;
        self.fleets_changed = true;
    }

    pub(crate) fn fleets_tab(&mut self, ui: &mut Ui, sh: &mut Shared, d: &DogmaData) {
        if self.fleet_index().is_none() {
            self.fleet_sel = self.fleets.first().map(|f| f.id);
        }
        // pilots in the open fleet who lack skills for their fit
        let warns: Vec<(PilotRef, Vec<Missing>)> = match self.fleet_index() {
            Some(fi) => {
                let r = self.result(d, sh, fi);
                let mut w: Vec<(PilotRef, Vec<Missing>)> = vec![];
                for (s, x) in self.fleets[fi].ships.iter().zip(&r.ships).filter(|(_, x)| !x.missing.is_empty()) {
                    match w.iter_mut().find(|(p, _)| *p == s.pilot) {
                        // a hypothetical pilot flying several fits: every skill they lack
                        Some((_, m)) => fleets::merge_missing(m, &x.missing),
                        None => w.push((s.pilot, x.missing.clone())),
                    }
                }
                w
            }
            None => vec![],
        };
        let h = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(vec2(SIDEBAR_W, h), Layout::top_down(Align::Min), |ui| {
                ui.set_width(SIDEBAR_W);
                egui::ScrollArea::vertical().id_salt("fleet_sidebar").auto_shrink([false, false]).show(ui, |ui| self.sidebar(ui, sh, d, &warns));
            });
            ui.add_space(16.0);
            let Some(fi) = self.fleet_index() else {
                ui.vertical(|ui| {
                    ui.add_space(60.0);
                    ui.label(RichText::new("No fleets yet").font(font_bold(16.0)));
                    ui.label(RichText::new("Start a fleet, then drag pilots onto the board and give each a fit.").color(MUTED));
                    ui.add_space(10.0);
                    if shaped_button(ui, "+ New fleet", true, 32.0).clicked() {
                        self.new_fleet();
                    }
                });
                return;
            };
            let res = self.result(d, sh, fi);
            let mid_w = (ui.available_width() - RIGHT_W - 16.0).max(320.0);
            ui.allocate_ui_with_layout(vec2(mid_w, h), Layout::top_down(Align::Min), |ui| {
                ui.set_width(mid_w);
                self.board_header(ui, fi, &res);
                // the fleet may have just been deleted
                if self.fleet_index() == Some(fi) {
                    self.board(ui, sh, d, fi, &res);
                }
            });
            // ships may have been added or removed on the board: work it out again (cached if not)
            let Some(fi) = self.fleet_index() else { return };
            let res = self.result(d, sh, fi);
            ui.add_space(16.0);
            ui.allocate_ui_with_layout(vec2(RIGHT_W, h), Layout::top_down(Align::Min), |ui| {
                ui.set_width(RIGHT_W);
                egui::ScrollArea::vertical().id_salt("fleet_totals").auto_shrink([false, false]).show(ui, |ui| self.totals(ui, sh, d, fi, &res));
            });
        });
        self.pilot_dialog(ui, sh, d);
        // a drag that ended anywhere is over
        if self.drag.is_some() && ui.input(|i| i.pointer.any_released()) {
            self.drag = None;
        }
    }

    // ------------------------------------------------------------------------------------ Sidebar

    fn sidebar(&mut self, ui: &mut Ui, sh: &Shared, d: &DogmaData, warns: &[(PilotRef, Vec<Missing>)]) {
        ui.label(RichText::new("Saved fleets").font(font_bold(12.5)).color(MUTED));
        ui.add_space(4.0);
        let mut open = None;
        for f in &self.fleets {
            let on = self.fleet_sel == Some(f.id);
            let (r, resp) = ui.allocate_exact_size(vec2(SIDEBAR_W, 36.0), Sense::click());
            let p = ui.painter();
            let border = if on {
                GOLD
            } else if resp.hovered() {
                GOLD_PALE
            } else {
                BORDER
            };
            shape(p, r, 8.0, CUT_SMALL, if on { SLOT_GOLD } else { CHARCOAL }, Stroke::new(1.0, border));
            let name = if f.name.is_empty() { "Unnamed fleet" } else { &f.name };
            p.text(pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, elide(p, name, font_bold(13.5), SIDEBAR_W - 60.0), font_bold(13.5), TEXT);
            p.text(pos2(r.right() - 12.0, r.center().y), Align2::RIGHT_CENTER, f.ships.len().to_string(), font(12.0), MUTED);
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                open = Some(f.id);
            }
            ui.add_space(4.0);
        }
        if let Some(id) = open
            && self.fleet_sel != Some(id)
        {
            self.fleet_sel = Some(id);
            self.ship_sel = None;
            self.settings_dirty = true;
        }
        if dashed_row(ui, "+ New fleet").clicked() {
            self.new_fleet();
        }
        ui.add_space(18.0);
        ui.label(RichText::new("Pilots").font(font_bold(12.5)).color(MUTED));
        ui.label(RichText::new("Drag a pilot into space, or click one and then the board. Their fit decides the role.").font(font(11.5)).color(MUTED));
        ui.add_space(6.0);
        let in_fleet: Vec<PilotRef> = self.fleet_index().map(|i| self.fleets[i].ships.iter().map(|s| s.pilot).collect()).unwrap_or_default();
        let has_fleet = self.fleet_index().is_some();
        let chars: Vec<(PilotRef, String, String)> = sh
            .accounts
            .iter()
            .map(|a| {
                let p = PilotRef::Character(a.character_id);
                let note = if in_fleet.contains(&p) {
                    "In this fleet · drag to move"
                } else if sh.has_skills(a.character_id) {
                    "Your character · synced skills"
                } else {
                    "Skills not synced yet"
                };
                (p, a.name.clone(), note.to_string())
            })
            .collect();
        for (p, name, note) in chars {
            let initial = name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
            self.pilot_chip(ui, d, warns, p, &name, &initial, &note, GOLD, has_fleet, false);
        }
        ui.add_space(12.0);
        ui.label(RichText::new("Hypothetical pilots").font(font_bold(12.5)).color(MUTED));
        ui.add_space(4.0);
        let hypos: Vec<(u64, String, String, String)> = self.hypos.iter().map(|h| (h.id, h.name.clone(), h.initial(), h.note())).collect();
        let mut act: Option<PilotAct> = None;
        for (id, name, initial, note) in hypos {
            let p = PilotRef::Hypo(id);
            let renaming = self.renaming.as_ref().is_some_and(|(r, _)| *r == id);
            let resp = self.pilot_chip(ui, d, warns, p, &name, &initial, &note, SUCCESS, has_fleet, renaming);
            if renaming {
                self.rename_box(ui, resp.rect);
                continue;
            }
            if resp.double_clicked() {
                self.renaming = Some((id, name.clone()));
                self.pick = None;
            }
            resp.context_menu(|ui| {
                if ui.button("Rename…").clicked() {
                    act = Some(PilotAct::Rename(id));
                }
                if ui.button("Edit skills…").clicked() {
                    act = Some(PilotAct::Edit(id));
                }
                if ui.button("Duplicate").clicked() {
                    act = Some(PilotAct::Duplicate(id));
                }
                ui.separator();
                if ui.button(RichText::new("Delete").color(ATTENTION)).clicked() {
                    act = Some(PilotAct::Delete(id));
                }
            });
        }
        if dashed_row(ui, "+ Add hypothetical pilot").clicked() {
            act = Some(PilotAct::Add);
        }
        if let Some(a) = act {
            self.pilot_act(d, a);
        }
    }

    // ------------------------------------------------------------------------------------- Header

    fn board_header(&mut self, ui: &mut Ui, fi: usize, res: &FleetResult) {
        let id = self.fleets[fi].id;
        ui.horizontal(|ui| {
            if ui.add(egui::TextEdit::singleline(&mut self.fleets[fi].name).font(font_bold(20.0)).desired_width(260.0).hint_text("Fleet name")).changed() {
                self.fleets_changed = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let confirming = self.confirm_delete_fleet == Some(id);
                if shaped_button(ui, if confirming { "Delete fleet — sure?" } else { "Delete fleet" }, confirming, 28.0).clicked() {
                    if confirming {
                        self.fleets.remove(fi);
                        self.fleet_sel = self.fleets.first().map(|f| f.id);
                        self.ship_sel = None;
                        self.confirm_delete_fleet = None;
                        self.fleets_changed = true;
                    } else {
                        self.confirm_delete_fleet = Some(id);
                    }
                }
            });
        });
        if fi >= self.fleets.len() || self.fleets[fi].id != id {
            return;
        }
        // "3 miners · 1 booster · 1 hauler · 2 without a fit"
        let mut n = [0usize; 5];
        for s in &res.ships {
            n[match s.role {
                Some(Role::Miner) => 0,
                Some(Role::Booster) => 1,
                Some(Role::Hauler) => 2,
                Some(Role::Guard) => 3,
                None => 4,
            }] += 1;
        }
        let words = [("miner", "miners"), ("booster", "boosters"), ("hauler", "haulers"), ("guard", "guards"), ("without a fit", "without a fit")];
        let parts: Vec<String> =
            n.iter().zip(words).filter(|(c, _)| **c > 0).map(|(c, (one, many))| format!("{c} {}", if *c == 1 { one } else { many })).collect();
        ui.label(RichText::new(if parts.is_empty() { "Nobody on the board yet".into() } else { parts.join(" · ") }).color(MUTED));
        ui.add_space(6.0);
        // legend, placing hint
        ui.horizontal(|ui| {
            for (role, label) in [
                (Some(Role::Booster), "Booster"),
                (Some(Role::Miner), "Miner"),
                (Some(Role::Hauler), "Hauler"),
                (Some(Role::Guard), "Guard"),
                (None, "No fit yet"),
            ] {
                let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                paint_glyph(ui.painter(), r.center(), role, 15.0, role.is_some());
                ui.label(RichText::new(label).font(font(11.5)).color(MUTED));
                ui.add_space(6.0);
            }
            let hint = match (self.drag, self.pick) {
                (Some(Drag::Pilot(p)), _) => Some(format!("Drop {} anywhere in space", self.pilot_name_plain(p))),
                (_, Some(p)) => Some(format!("Click anywhere in space to place {}", self.pilot_name_plain(p))),
                _ => None,
            };
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| match hint {
                Some(h) => {
                    ui.label(RichText::new(h).font(font_bold(12.5)).color(GOLD_PALE));
                }
                None => {
                    ui.label(RichText::new("Drag empty space to move around").font(font(11.5)).color(MUTED));
                }
            });
        });
        ui.add_space(6.0);
    }

    fn pilot_name_plain(&self, p: PilotRef) -> String {
        match p {
            PilotRef::AllV => "an All V pilot".into(),
            PilotRef::Character(_) => "your character".into(),
            PilotRef::Hypo(_) => pilot_name(&[], &self.hypos, p),
        }
    }

    /// A pilot card in the sidebar: drag it in, or click it and then the board. Shows the missing
    /// skills warning when the pilot is in the open fleet and lacks skills for its fit.
    #[allow(clippy::too_many_arguments)]
    fn pilot_chip(
        &mut self,
        ui: &mut Ui,
        d: &DogmaData,
        warns: &[(PilotRef, Vec<Missing>)],
        p: PilotRef,
        name: &str,
        initial: &str,
        note: &str,
        dot: Color32,
        has_fleet: bool,
        renaming: bool,
    ) -> egui::Response {
        let picked = self.pick == Some(p);
        let (r, resp) = ui.allocate_exact_size(vec2(SIDEBAR_W, 46.0), Sense::click_and_drag());
        let pa = ui.painter();
        let border = if picked || renaming {
            GOLD
        } else if resp.hovered() {
            GOLD_PALE
        } else {
            BORDER
        };
        shape(pa, r, 8.0, CUT_SMALL, CHARCOAL, Stroke::new(1.0, border));
        let c = pos2(r.left() + 24.0, r.center().y);
        pa.circle_filled(c, 14.0, dot);
        pa.text(c, Align2::CENTER_CENTER, initial, font_bold(12.0), GROUND);
        if !renaming {
            pa.text(pos2(r.left() + 46.0, r.top() + 15.0), Align2::LEFT_CENTER, elide(pa, name, font_bold(13.0), SIDEBAR_W - 56.0), font_bold(13.0), TEXT);
        }
        let warn = warns.iter().find(|(w, _)| *w == p).map(|(_, m)| m);
        match warn {
            Some(m) => {
                warn_badge(pa, c + vec2(10.5, -10.5), CHARCOAL);
                let n = fleets::unusable(m);
                let lead = "In this fleet · ";
                let at = pos2(r.left() + 46.0, r.top() + 32.0);
                let lw = pa.text(at, Align2::LEFT_CENTER, lead, font(11.5), MUTED).width();
                let rest = format!("can't use {n} item{}", if n == 1 { "" } else { "s" });
                pa.text(at + vec2(lw, 0.0), Align2::LEFT_CENTER, elide(pa, &rest, font(11.5), SIDEBAR_W - 56.0 - lw), font(11.5), ATTENTION);
            }
            None => {
                pa.text(pos2(r.left() + 46.0, r.top() + 32.0), Align2::LEFT_CENTER, elide(pa, note, font(11.5), SIDEBAR_W - 56.0), font(11.5), MUTED);
            }
        }
        let resp = match warn {
            Some(m) if !renaming => resp.on_hover_ui(|ui| missing_tip(ui, d, name, m)),
            _ => resp,
        };
        ui.add_space(4.0);
        if !has_fleet || renaming {
            return resp;
        }
        if resp.drag_started() {
            self.drag = Some(Drag::Pilot(p));
            self.pick = None;
        }
        let resp = resp.on_hover_cursor(CursorIcon::Grab);
        if resp.clicked() {
            self.pick = if picked { None } else { Some(p) };
        }
        resp
    }

    /// Typing over a pilot's name on its card: Enter or clicking away keeps a free name, Esc cancels.
    fn rename_box(&mut self, ui: &mut Ui, chip: Rect) {
        let Some((id, mut text)) = self.renaming.take() else { return };
        let area = Rect::from_min_size(pos2(chip.left() + 44.0, chip.top() + 5.0), vec2(SIDEBAR_W - 54.0, 21.0));
        let edit = egui::TextEdit::singleline(&mut text).font(font_bold(13.0)).margin(egui::Margin::symmetric(4, 1)).id(ui.scope_id().with(("fleet_rename", id)));
        let r = ui.put(area, edit);
        if !r.has_focus() && !r.lost_focus() {
            r.request_focus();
        }
        let taken = crate::pilots::name_taken(&self.hypos, &text, Some(id));
        if taken {
            ui.painter().text(pos2(chip.left() + 46.0, chip.top() + 34.0), Align2::LEFT_CENTER, "Name already used", font(11.0), ATTENTION);
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            return;
        }
        if r.lost_focus() {
            if !taken && !text.trim().is_empty()
                && let Some(h) = self.hypos.iter_mut().find(|h| h.id == id)
            {
                h.name = text.trim().to_string();
                self.hypos_changed = true;
            }
            return;
        }
        self.renaming = Some((id, text));
    }

    fn pilot_act(&mut self, d: &DogmaData, a: PilotAct) {
        use crate::pilots::{self, Hypo};
        match a {
            PilotAct::Add => {
                let h = Hypo::new(pilots::next_id(&self.hypos), pilots::free_name(&self.hypos, "Pilot", true));
                self.pilot_edit = Some(crate::pilot_editor::PilotEdit::new(&h, d, &self.fits));
                self.hypos.push(h);
                self.hypos_changed = true;
            }
            PilotAct::Rename(id) => {
                self.renaming = self.hypos.iter().find(|h| h.id == id).map(|h| (id, h.name.clone()));
            }
            PilotAct::Edit(id) => {
                if let Some(h) = self.hypos.iter().find(|h| h.id == id) {
                    self.pilot_edit = Some(crate::pilot_editor::PilotEdit::new(h, d, &self.fits));
                }
            }
            PilotAct::Duplicate(id) => {
                if let Some(h) = self.hypos.iter().find(|h| h.id == id).cloned() {
                    let name = pilots::free_name(&self.hypos, &format!("{} copy", h.name), false);
                    let copy = Hypo { id: pilots::next_id(&self.hypos), name, levels: h.levels, implants: h.implants };
                    self.hypos.push(copy);
                    self.hypos_changed = true;
                }
            }
            PilotAct::Delete(id) => {
                let gone = pilots::delete(&mut self.hypos, id, &mut self.fleets);
                if self.ship_sel.is_some_and(|s| gone.contains(&s)) {
                    self.ship_sel = None;
                    self.editing = None;
                }
                if self.pick == Some(PilotRef::Hypo(id)) {
                    self.pick = None;
                }
                self.hypos_changed = true;
                self.fleets_changed = true;
            }
        }
    }

    // -------------------------------------------------------------------------------------- Board

    fn board(&mut self, ui: &mut Ui, sh: &Shared, d: &DogmaData, fi: usize, res: &FleetResult) {
        let avail = ui.available_size();
        let (rect, _) = ui.allocate_exact_size(vec2(avail.x, avail.y.max(360.0)), Sense::hover());
        let fid = self.fleets[fi].id;
        let bg = ui.interact(rect, ui.scope_id().with(("fleet_board", fid)), Sense::click_and_drag());
        let pan = *self.pans.entry(fid).or_insert_with(|| centred(&self.fleets[fi], rect.size()));
        let placing = self.drag.is_some() || self.pick.is_some();
        let to_screen = |c: i32, r: i32| rect.min + pan + cell_centre(c, r);
        let cell_at = |p: Pos2| {
            let v = p - rect.min - pan;
            ((v.x / CW).floor() as i32, (v.y / CH).floor() as i32)
        };

        // background, scenery, grid
        let painter = ui.painter_at(rect);
        shape(
            &painter,
            rect,
            14.0,
            CUT,
            Color32::from_rgb(0x10, 0x0f, 0x0e),
            Stroke::new(1.0, if placing { Color32::from_rgb(0x8a, 0x6a, 0x2e) } else { BORDER }),
        );
        let mut rocks: Vec<(Pos2, f32)> = vec![];
        let (tx0, ty0) = ((-pan.x / TILE.x).floor() as i32, (-pan.y / TILE.y).floor() as i32);
        for tx in tx0..=tx0 + (rect.width() / TILE.x).ceil() as i32 + 1 {
            for ty in ty0..=ty0 + (rect.height() / TILE.y).ceil() as i32 + 1 {
                let o = rect.min + pan + vec2(tx as f32 * TILE.x, ty as f32 * TILE.y);
                let mut rng = Rng((tx.wrapping_mul(7_919) ^ ty.wrapping_mul(104_729)) as u32 ^ 0x5eed);
                for _ in 0..70 {
                    let p = o + vec2(rng.next() * TILE.x, rng.next() * TILE.y);
                    painter.circle_filled(p, 0.5 + rng.next(), Color32::from_rgb(0xb8, 0xb2, 0xaa).gamma_multiply(0.25 + rng.next() * 0.5));
                }
                for (k, (x, y, rad)) in ROCKS.iter().enumerate() {
                    let c = o + vec2(*x, *y);
                    rocks.push((c, *rad));
                    if !rect.expand(rad * 1.2).contains(c) {
                        continue;
                    }
                    let pts: Vec<Pos2> = (0..8)
                        .map(|i| {
                            let a = i as f32 / 8.0 * std::f32::consts::TAU + rng.next() * 0.5;
                            let dd = rad * (0.72 + rng.next() * 0.32);
                            c + vec2(a.cos(), a.sin()) * dd
                        })
                        .collect();
                    let edge = if k < 6 { Color32::from_rgb(0x6d, 0x65, 0x85) } else { Color32::from_rgb(0x3e, 0x3a, 0x44) };
                    painter.add(egui::epaint::PathShape::convex_polygon(pts, Color32::from_rgb(0x1c, 0x1b, 0x1d), Stroke::new(1.6, edge)));
                }
            }
        }
        let grid_a = if placing { 0.35 } else { 0.1 };
        let (c0, r0) = cell_at(rect.min);
        for c in c0..=c0 + (rect.width() / CW) as i32 + 1 {
            for r in r0..=r0 + (rect.height() / CH) as i32 + 1 {
                painter.circle_filled(to_screen(c, r), 1.6, GOLD_PALE.gamma_multiply(grid_a));
            }
        }

        // booster rings and harvester beams, under the ships
        let ships = self.fleets[fi].ships.clone();
        let anim = if animations() { ui.input(|i| i.time) as f32 * 14.0 } else { 0.0 };
        for (s, r) in ships.iter().zip(&res.ships) {
            let at = to_screen(s.c, s.r);
            if r.role == Some(Role::Booster) && res.boosters.iter().any(|&b| ships[b].id == s.id) {
                painter.circle_filled(at, RING_R, GOLD.gamma_multiply(0.035));
                let pts: Vec<Pos2> = (0..=96).map(|i| at + Vec2::angled(i as f32 / 96.0 * std::f32::consts::TAU) * RING_R).collect();
                painter.extend(Shape::dashed_line(&pts, Stroke::new(1.0, GOLD.gamma_multiply(0.35)), 3.0, 7.0));
            }
            if r.role == Some(Role::Miner)
                && !r.rates.is_empty()
                && let Some((rc, _)) = rocks.iter().filter(|(c, _)| c.distance(at) < BEAM_REACH).min_by(|a, b| a.0.distance(at).total_cmp(&b.0.distance(at)))
            {
                beam(&painter, at, *rc, anim);
            }
        }
        if animations() && res.ships.iter().any(|r| r.role == Some(Role::Miner) && !r.rates.is_empty()) {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
        }

        // panning: drag empty space
        if bg.dragged() && self.drag.is_none() {
            *self.pans.get_mut(&fid).unwrap() += bg.drag_delta();
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if bg.hovered() && self.pick.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        } else if bg.hovered() && self.drag.is_none() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }

        // ships
        let mut clicked_ship = None;
        for (s, r) in ships.iter().zip(&res.ships) {
            let at = to_screen(s.c, s.r);
            if !rect.expand(60.0).contains(at) {
                continue;
            }
            let moving = self.drag == Some(Drag::Ship(s.id));
            let hit = Rect::from_center_size(at, Vec2::splat(56.0));
            let resp = ui.interact(hit.intersect(rect), ui.scope_id().with(("fleet_ship", fid, s.id)), Sense::click_and_drag());
            if resp.drag_started() {
                self.drag = Some(Drag::Ship(s.id));
            }
            if resp.clicked() {
                clicked_ship = Some(s.id);
            }
            let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
            let sel = self.ship_sel == Some(s.id);
            if sel {
                painter.circle_filled(at, 30.0, GOLD.gamma_multiply(0.10));
                painter.circle_stroke(at, 30.0, Stroke::new(2.0, GOLD.gamma_multiply(0.55)));
            }
            let size = glyph_size(r.role) * if resp.hovered() { 1.08 } else { 1.0 };
            paint_glyph(&painter, at, r.role, size, r.role.is_some() && !moving);
            if !r.missing.is_empty() && !moving {
                warn_badge(&painter, at + vec2(15.0, -15.0), Color32::from_rgb(0x0f, 0x0e, 0x0d));
            }
            let (sub, col) = Self::ship_line(d, r, res);
            let name = pilot_name(&sh.accounts, &self.hypos, s.pilot);
            let full = format!("{name} · {sub}");
            label_pair(&painter, at + vec2(0.0, 30.0), &name, &sub, col);
            if resp.hovered()
                && (painter.layout_no_wrap(name.clone(), font(12.0), TEXT).size().x > 94.0
                    || painter.layout_no_wrap(sub.clone(), font(11.0), TEXT).size().x > 94.0)
            {
                resp.on_hover_text(full);
            }
        }

        // a pilot or ship being dragged follows the pointer
        let pointer = ui.input(|i| i.pointer.hover_pos());
        if let (Some(drag), Some(pt)) = (self.drag, pointer) {
            let fg = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("fleet_drag_ghost")));
            let role = match drag {
                Drag::Ship(id) => ships.iter().position(|s| s.id == id).and_then(|k| res.ships.get(k).and_then(|r| r.role)),
                Drag::Pilot(_) => None,
            };
            if rect.contains(pt) {
                let (c, r) = cell_at(pt);
                painter.circle_stroke(to_screen(c, r), 26.0, Stroke::new(1.0, GOLD_PALE.gamma_multiply(0.5)));
            }
            paint_glyph(&fg, pt, role, 40.0, matches!(drag, Drag::Ship(_)));
            if ui.input(|i| i.pointer.any_released()) && rect.contains(pt) {
                let (c, r) = cell_at(pt);
                match drag {
                    Drag::Pilot(p) => self.place(fi, p, c, r),
                    Drag::Ship(id) => {
                        let f = &mut self.fleets[fi];
                        let (c, r) = f.free_cell(c, r, Some(id));
                        if let Some(s) = f.ships.iter_mut().find(|s| s.id == id) {
                            s.c = c;
                            s.r = r;
                        }
                        self.fleets_changed = true;
                    }
                }
                self.drag = None;
            }
        }

        // clicks: a ship opens its card; space places a picked pilot or closes the card
        if let Some(id) = clicked_ship {
            self.ship_sel = if self.ship_sel == Some(id) { None } else { Some(id) };
            self.editing = None;
        } else if bg.clicked() {
            if let (Some(p), Some(pt)) = (self.pick, bg.interact_pointer_pos()) {
                let (c, r) = cell_at(pt);
                self.place(fi, p, c, r);
            } else {
                self.ship_sel = None;
                self.editing = None;
            }
        }

        // a ship was just placed or moved off the list: the worked-out numbers no longer line up with
        // the ships, so skip what needs them until the next frame
        if self.fleets[fi].ships.len() != res.ships.len() {
            ui.ctx().request_repaint();
            return;
        }
        self.edge_arrows(ui, sh, &painter, rect, fi, res);

        // Centre fleet
        let br = Rect::from_min_size(pos2(rect.right() - 112.0, rect.top() + 10.0), vec2(100.0, 28.0));
        let b = ui.interact(br, ui.scope_id().with(("fleet_centre", fid)), Sense::click());
        shape(&painter, br, 6.0, CUT_SMALL, Color32::from_rgba_unmultiplied(15, 14, 13, 220), Stroke::new(1.0, if b.hovered() { GOLD_PALE } else { BORDER }));
        painter.text(br.center(), Align2::CENTER_CENTER, "Centre fleet", font(12.5), TEXT);
        if b.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            self.pans.insert(fid, centred(&self.fleets[fi], rect.size()));
        }
        if self.fleets[fi].ships.is_empty() {
            painter.text(rect.center(), Align2::CENTER_CENTER, "Drag a pilot from the left into space", font(14.0), MUTED);
        }

        // the open ship's card
        if let Some(sid) = self.ship_sel
            && let Some(k) = self.fleets[fi].ships.iter().position(|s| s.id == sid)
        {
            let s = &self.fleets[fi].ships[k];
            let at = to_screen(s.c, s.r);
            if rect.contains(at) {
                self.card(ui, sh, d, fi, k, at, rect, res);
            }
        }
    }

    /// The line under a ship, and its colour.
    fn ship_line(d: &DogmaData, r: &ShipResult, res: &FleetResult) -> (String, Color32) {
        let hull = r.fit.as_ref().map_or_else(String::new, |f| d.name(f.ship));
        match r.role {
            None => ("Pick a fit".into(), ATTENTION),
            Some(Role::Guard) => (format!("{hull} · on watch"), role_colour(Role::Guard)),
            Some(Role::Hauler) => match r.fill {
                Some((h, _)) => (format!("{hull} · {}", hm(h)), role_colour(Role::Hauler)),
                None => (format!("{hull} · nothing to fill"), MUTED),
            },
            Some(Role::Miner | Role::Booster) => {
                if let Some(c) = &r.cant {
                    return (c.clone(), ATTENTION);
                }
                if r.rates.is_empty() {
                    let col = if r.role == Some(Role::Booster) { GOLD } else { MUTED };
                    return (format!("{hull} · boosting"), col);
                }
                (format!("{hull} · {}", rate_text(res, r.m3h)), GOLD_PALE)
            }
        }
    }

    fn edge_arrows(&mut self, ui: &mut Ui, sh: &Shared, painter: &egui::Painter, rect: Rect, fi: usize, res: &FleetResult) {
        const M: f32 = 22.0;
        let fid = self.fleets[fi].id;
        let pan = self.pans.get(&fid).copied().unwrap_or_default();
        let centre = rect.center();
        let mut groups: Vec<(String, Pos2, f32, Vec<usize>)> = vec![];
        for (k, s) in self.fleets[fi].ships.iter().enumerate() {
            let at = rect.min + pan + cell_centre(s.c, s.r);
            if rect.shrink(8.0).contains(at) {
                continue;
            }
            let dv = at - centre;
            let tx = if dv.x.abs() > 1e-3 { (rect.width() / 2.0 - M) / dv.x.abs() } else { f32::MAX };
            let ty = if dv.y.abs() > 1e-3 { (rect.height() / 2.0 - M) / dv.y.abs() } else { f32::MAX };
            let p = centre + dv * tx.min(ty);
            let side = if p.x <= rect.left() + M + 1.0 {
                'l'
            } else if p.x >= rect.right() - M - 1.0 {
                'r'
            } else if p.y <= rect.top() + M + 1.0 {
                't'
            } else {
                'b'
            };
            let along = if side == 'l' || side == 'r' { p.y - rect.top() } else { p.x - rect.left() };
            let key = format!("{side}{}", (along / 70.0).round() as i32);
            match groups.iter_mut().find(|g| g.0 == key) {
                Some(g) => g.3.push(k),
                None => groups.push((key, p, dv.angle(), vec![k])),
            }
        }
        for (key, p, angle, members) in groups {
            let roles: Vec<Option<Role>> = members.iter().map(|&k| res.ships[k].role).collect();
            let col = if roles.iter().all(|r| *r == roles[0]) { roles[0].map_or(MUTED, role_colour) } else { TEXT };
            let r = Rect::from_center_size(p, Vec2::splat(30.0));
            let resp = ui.interact(r, ui.scope_id().with(("fleet_arrow", fid, key)), Sense::click());
            painter.circle_filled(p, 15.0, Color32::from_rgba_unmultiplied(15, 14, 13, 225));
            painter.circle_stroke(p, 15.0, Stroke::new(if resp.hovered() { 1.6 } else { 1.0 }, col));
            let rot = |v: Vec2| p + Vec2::angled(angle) * v.x + Vec2::angled(angle + std::f32::consts::FRAC_PI_2) * v.y;
            painter.add(Shape::line(vec![rot(vec2(-3.0, -5.0)), rot(vec2(4.0, 0.0)), rot(vec2(-3.0, 5.0))], Stroke::new(2.2, col)));
            if members.len() > 1 {
                let b = pos2(p.x + 11.0, p.y - 11.0);
                painter.circle_filled(b, 8.5, col);
                painter.text(b, Align2::CENTER_CENTER, members.len().to_string(), font_bold(10.0), GROUND);
            }
            let names: Vec<String> = members.iter().map(|&k| pilot_name(&sh.accounts, &self.hypos, self.fleets[fi].ships[k].pilot)).collect();
            let tip = if members.len() > 1 { format!("{} ships this way: {}", members.len(), names.join(", ")) } else { format!("Off the edge: {}", names[0]) };
            let resp = resp.on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand);
            if resp.clicked() {
                let s = &self.fleets[fi].ships[members[0]];
                self.pans.insert(fid, rect.size() / 2.0 - cell_centre(s.c, s.r));
            }
        }
    }

    // --------------------------------------------------------------------------------------- Card

    #[allow(clippy::too_many_arguments)]
    fn card(&mut self, ui: &mut Ui, sh: &Shared, d: &DogmaData, fi: usize, k: usize, at: Pos2, board: Rect, res: &FleetResult) {
        let w = if self.work_open { CARD_WORK_W } else { CARD_W };
        let x = if at.x - board.left() <= board.width() / 2.0 { at.x + 40.0 } else { at.x - 40.0 - w };
        let y = (at.y - 30.0).clamp(board.top() + 6.0, (board.bottom() - 280.0).max(board.top() + 6.0));
        let ship = self.fleets[fi].ships[k].clone();
        let r = &res.ships[k];
        egui::Area::new(egui::Id::unique(("fleet_card", ship.id))).order(egui::Order::Foreground).fixed_pos(pos2(x, y)).constrain_to(board).show(
            ui.ctx(),
            |ui| {
                let shadow = egui::epaint::Shadow { offset: [0, 10], blur: 30, spread: 0, color: Color32::from_black_alpha(140) };
                egui::Frame::new().shadow(shadow).corner_radius(frame_radius(12)).show(ui, |ui| {
                    let fill = Color32::from_rgba_unmultiplied(29, 27, 26, 245);
                    let stroke = Stroke::new(1.0, Color32::from_rgb(0x4a, 0x45, 0x40));
                    card_frame(ui, fill, stroke, egui::Margin::symmetric(12, 10), 0.0, |ui| {
                        ui.set_width(w - 24.0);
                        self.card_body(ui, sh, d, fi, k, &ship, r, res);
                    });
                });
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn card_body(&mut self, ui: &mut Ui, sh: &Shared, d: &DogmaData, fi: usize, k: usize, ship: &Ship, r: &ShipResult, res: &FleetResult) {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(pilot_name(&sh.accounts, &self.hypos, ship.pilot)).font(font_bold(14.0)));
                let role = match r.role {
                    Some(ro) => format!("{} · from the fit", ro.label()),
                    None => "No fit yet".into(),
                };
                ui.label(RichText::new(role).font(font(11.5)).color(r.role.map_or(MUTED, role_colour)));
            });
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                if ui.add(egui::Button::new(RichText::new("×").font(font_bold(18.0)).color(MUTED)).frame(false)).on_hover_text("Close").clicked() {
                    self.ship_sel = None;
                    self.editing = None;
                }
            });
        });
        // fit picker: every fit, with its role
        let current = ship.fit.and_then(|f| self.fits.iter().find(|x| x.id == f));
        let shown = current.map_or_else(|| "Choose a fit…".to_string(), |f| f.name.clone());
        let mut choice = ship.fit;
        let mut order: Vec<usize> = (0..self.fits.len()).collect();
        order.sort_by_cached_key(|&i| (d.name(self.fits[i].fit.ship), self.fits[i].name.to_lowercase()));
        egui::ComboBox::from_id_salt(("fleet_ship_fit", ship.id)).width(ui.available_width()).height(420.0).selected_text(shown).show_ui(ui, |ui| {
            ui.selectable_value(&mut choice, None, RichText::new("No fit").color(MUTED));
            for i in order {
                let f = &self.fits[i];
                let role = f.role(d);
                ui.selectable_value(&mut choice, Some(f.id), RichText::new(format!("{} — {} · {}", f.name, d.name(f.fit.ship), role.label())));
            }
        });
        if choice != ship.fit {
            let s = &mut self.fleets[fi].ships[k];
            s.fit = choice;
            s.bursts_off.clear();
            s.holds = None;
            s.overrides.clear();
            self.editing = None;
            self.fleets_changed = true;
        }
        if self.fits.is_empty() {
            ui.label(RichText::new("No fits yet: add one on the Fits tab.").font(font(11.5)).color(ATTENTION));
        }
        if r.no_skills {
            ui.label(RichText::new("Skills not synced: worked out with none. Sync or log in again.").font(font(11.5)).color(ATTENTION));
        }
        if !r.missing.is_empty() {
            missing_box(ui, d, &r.missing, sh.test);
        }
        // result line, Working, Remove
        let (line, col) = match r.role {
            None => ("Pick a fit".to_string(), ATTENTION),
            Some(Role::Guard) => ("Planning only: guards don't change the numbers".to_string(), MUTED),
            Some(Role::Hauler) => match r.fill {
                Some((h, _)) => (format!("= full in {}", hm(h)), GOLD),
                None => ("Nothing mining yet".into(), MUTED),
            },
            Some(_) => match &r.cant {
                Some(c) => (c.clone(), ATTENTION),
                None if r.rates.is_empty() => ("Boosting only".into(), MUTED),
                None => (format!("= {}", rate_text(res, r.m3h)), GOLD),
            },
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(line).font(font_bold(13.5)).color(col));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(egui::Button::new(RichText::new("Remove").font(font(12.0)).color(ATTENTION)).frame(false)).clicked() {
                    self.fleets[fi].ships.remove(k);
                    self.ship_sel = None;
                    self.editing = None;
                    self.fleets_changed = true;
                }
                if !r.amount_chips.is_empty() || !r.holds.is_empty() {
                    let label = if self.work_open { "Hide working" } else { "Working ›" };
                    if ui.add(egui::Button::new(RichText::new(label).font(font(12.0)).color(GOLD_PALE)).frame(false)).clicked() {
                        self.work_open = !self.work_open;
                        self.settings_dirty = true;
                    }
                }
            });
        });
        if k >= self.fleets[fi].ships.len() || self.fleets[fi].ships[k].id != ship.id {
            return; // removed
        }
        if let Some(fit) = &r.fit {
            implants_line(ui, sh, d, ship.pilot, &fit.implants);
        }
        // crystals: per ship, since pilots' skills differ
        if r.fit.as_ref().is_some_and(|f| f.modules.iter().any(|m| crate::fits::takes_crystals(d, m.type_id))) {
            let mut c = ship.crystal;
            ui.horizontal(|ui| {
                ui.label(RichText::new("Crystal").font(font_bold(12.0)).color(GOLD_PALE));
                for (t, label) in [(1u8, "I"), (2, "II")] {
                    if shaped_button(ui, label, c.tech == t, 24.0).clicked() {
                        c.tech = t;
                    }
                }
                ui.add_space(6.0);
                for kind in ['A', 'B', 'C'] {
                    if shaped_button(ui, &kind.to_string(), c.kind == kind, 24.0).clicked() {
                        c.kind = kind;
                    }
                }
            });
            if let Some(ch) = r.rates.iter().find_map(|x| x.charge) {
                ui.label(RichText::new(d.name(ch)).font(font(11.5)).color(MUTED));
            } else if res.units_h.is_none() {
                ui.label(RichText::new("Pick what the fleet mines to load the crystal for it").font(font(11.5)).color(MUTED));
            }
            if c != ship.crystal {
                self.fleets[fi].ships[k].crystal = c;
                self.fleets_changed = true;
            }
        }
        // industrial core and bursts
        if r.has_core {
            let mut on = ship.core.unwrap_or(true);
            if ui.checkbox(&mut on, "Industrial core on").on_hover_text("Needed to compress; boosts bursts and mining drones").changed() {
                self.fleets[fi].ships[k].core = Some(on);
                self.fleets_changed = true;
            }
        }
        if !r.bursts.is_empty() {
            let fit = r.fit.as_ref().expect("bursts come from a fit");
            let fitted_on = r.bursts.iter().filter(|(i, _)| !ship.bursts_off.contains(i)).count();
            let running = r.bursts.iter().filter(|(_, on)| *on).count();
            ui.label(RichText::new("Bursts").font(font_bold(12.0)).color(GOLD_PALE));
            let short = |c: u32| d.name(c).replace("Mining Laser ", "").replace("Mining ", "").replace(" Charge", "");
            for (i, on) in &r.bursts {
                let m = &fit.modules[*i];
                let mut use_it = !ship.bursts_off.contains(i);
                ui.horizontal(|ui| {
                    let tip = if use_it && !on { "Can't run: over the hull's limit" } else { "Count this burst" };
                    if ui.checkbox(&mut use_it, "").on_hover_text(tip).changed() {
                        let s = &mut self.fleets[fi].ships[k];
                        if use_it {
                            s.bursts_off.retain(|x| x != i);
                        } else {
                            s.bursts_off.push(*i);
                        }
                        self.fleets_changed = true;
                    }
                    // the charge it runs: chosen here, per ship
                    let mut pick = m.charge;
                    let shown = m.charge.map_or("no charge".to_string(), short);
                    let col = if *on { TEXT } else { MUTED };
                    egui::ComboBox::from_id_salt(("fleet_burst_charge", ship.id, *i))
                        .width(ui.available_width() - 8.0)
                        .selected_text(RichText::new(format!("{shown}{}", if use_it && !on { " (can't run)" } else { "" })).font(font(12.0)).color(col))
                        .show_ui(ui, |ui| {
                            for c in d.charges_for(m.type_id) {
                                ui.selectable_value(&mut pick, Some(c), short(c));
                            }
                        });
                    if pick != m.charge
                        && let Some(c) = pick
                    {
                        let s = &mut self.fleets[fi].ships[k];
                        s.charges.retain(|(x, _)| x != i);
                        s.charges.push((*i, c));
                        self.fleets_changed = true;
                    }
                });
            }
            if running < fitted_on {
                ui.label(
                    RichText::new(format!("Only {running} can run on a {} — untick the ones not to count", d.name(fit.ship))).font(font(11.5)).color(ATTENTION),
                );
            }
        }
        // hauler holds
        if !r.holds.is_empty() {
            ui.label(RichText::new("Holds to fill").font(font_bold(12.0)).color(GOLD_PALE));
            for (label, m3, on) in &r.holds {
                let mut v = *on;
                if ui.checkbox(&mut v, RichText::new(format!("{label} · {} m³", thousands(m3.round() as u64))).font(font(12.0))).changed() {
                    let mut list: Vec<String> = r.holds.iter().filter(|h| h.2).map(|h| h.0.to_string()).collect();
                    if v {
                        list.push(label.to_string());
                    } else {
                        list.retain(|x| x != label);
                    }
                    self.fleets[fi].ships[k].holds = Some(list);
                    self.fleets_changed = true;
                }
            }
        }
        if self.work_open {
            self.working(ui, d, fi, k, ship, r, res);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn working(&mut self, ui: &mut Ui, d: &DogmaData, fi: usize, k: usize, ship: &Ship, r: &ShipResult, res: &FleetResult) {
        ui.separator();
        if r.role == Some(Role::Hauler) {
            let m3: f64 = r.holds.iter().filter(|h| h.2).map(|h| h.1).sum();
            ui.label(
                RichText::new(format!("{} m³ of holds ÷ {} m³/h mined", thousands(m3.round() as u64), thousands(res.m3h.round() as u64))).font(font(12.0)),
            );
            if let Some((ratio, _, m)) = res.compress {
                ui.label(RichText::new(format!("× {:.0} compressed ({})", 1.0 / ratio, d.name(m))).font(font(12.0)).color(SUCCESS));
            }
            return;
        }
        for (title, chips, unit) in [("Per cycle", &r.amount_chips, "m³"), ("Cycle time", &r.cycle_chips, "s")] {
            if chips.is_empty() {
                continue;
            }
            let total: f64 = chips.iter().map(|c| c.value).product();
            ui.label(RichText::new(format!("{title} = {} {unit}", trim(total))).font(font_bold(12.0)).color(GOLD_PALE));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                for (n, c) in chips.iter().enumerate() {
                    let val = if n == 0 {
                        format!("{} {unit}", trim(c.value))
                    } else {
                        format!("×{:.3}", c.value).trim_end_matches('0').trim_end_matches('.').to_string()
                    };
                    let txt = RichText::new(format!("{val}\n{}", c.label)).font(font(11.5)).color(if c.overridden { ATTENTION } else { GOLD_PALE });
                    let b = ui.add(
                        egui::Button::new(txt)
                            .fill(Color32::from_rgb(0x1d, 0x1b, 0x1a))
                            .stroke(Stroke::new(1.0, Color32::from_rgb(0x3d, 0x38, 0x34)))
                            .corner_radius(frame_radius(8)),
                    );
                    let tip = format!("{}{} · click to type over", c.source, if c.overridden { " (typed over)" } else { "" });
                    if b.on_hover_text(tip).clicked() {
                        self.editing = Some((ship.id, c.key.clone(), c.value));
                    }
                }
            });
        }
        if let Some((sid, key, mut v)) = self.editing.clone()
            && sid == ship.id
        {
            ui.horizontal(|ui| {
                ui.label(RichText::new(key.split('.').nth(1).unwrap_or("")).font(font(12.0)).color(MUTED));
                let changed = ui.add(egui::DragValue::new(&mut v).speed(0.01).max_decimals(4)).changed();
                if changed {
                    self.editing = Some((sid, key.clone(), v));
                }
                let s = &mut self.fleets[fi].ships[k];
                if ui.small_button("Set").clicked() {
                    s.overrides.retain(|(x, _)| *x != key);
                    s.overrides.push((key.clone(), v));
                    self.editing = None;
                    self.fleets_changed = true;
                }
                if s.overrides.iter().any(|(x, _)| *x == key) && ui.small_button("Use game value").clicked() {
                    s.overrides.retain(|(x, _)| *x != key);
                    self.editing = None;
                    self.fleets_changed = true;
                }
            });
        }
        let n = r.rates.len();
        let drones = r.rates.iter().filter(|x| x.drone).count();
        let mut note = format!(
            "{} running",
            if drones == n {
                format!("{n} drones")
            } else if drones > 0 {
                format!("{} modules + {drones} drones", n - drones)
            } else {
                format!("{n} modules")
            }
        );
        if r.rates.first().is_some_and(|x| x.crit_chance > 0.0) {
            note.push_str(" · output includes expected crits");
        }
        ui.label(RichText::new(note).font(font(11.0)).color(MUTED));
    }

    // ----------------------------------------------------------------------------- Right column

    fn totals(&mut self, ui: &mut Ui, sh: &Shared, d: &DogmaData, fi: usize, res: &FleetResult) {
        let target = self.fleets[fi].target;
        let kind = target.map(|t| fleets::target_kind(d, t));
        // what the fleet is mining
        ui.label(RichText::new("Mining").font(font_bold(12.5)).color(MUTED));
        let shown = target.map_or_else(|| "Pick what the fleet mines…".to_string(), |t| d.name(t));
        let mut pick = target;
        let search = &mut self.target_search;
        egui::ComboBox::from_id_salt(("fleet_target", self.fleets[fi].id)).width(RIGHT_W - 14.0).height(460.0).selected_text(shown).show_ui(ui, |ui| {
            ui.add(egui::TextEdit::singleline(search).hint_text("Search ore, ice or gas").desired_width(f32::INFINITY));
            let q = search.trim().to_lowercase();
            let mut last = String::new();
            for t in fleets::targets(d) {
                let name = d.name(t);
                let group = d.group_name(t).to_string();
                if !q.is_empty() && !name.to_lowercase().contains(&q) && !group.to_lowercase().contains(&q) {
                    continue;
                }
                if group != last {
                    ui.label(RichText::new(&group).font(font_bold(11.0)).color(GOLD_PALE));
                    last = group;
                }
                ui.selectable_value(&mut pick, Some(t), name);
            }
        });
        if pick != target {
            self.fleets[fi].target = pick;
            self.fleets_changed = true;
        }
        ui.add_space(10.0);
        let fleet_ships = self.fleets[fi].ships.clone();
        panel(ui, |ui| {
            let label = match target {
                Some(t) => format!("Fleet output · {}", d.name(t)),
                None => "Fleet output".into(),
            };
            ui.label(RichText::new(label).font(font(12.0)).color(MUTED));
            match (kind, res.units_h) {
                (Some(Kind::Ice), Some(u)) => {
                    ui.label(RichText::new(thousands(u.round() as u64)).font(font_bold(38.0)).color(GOLD));
                    ui.label("units per hour");
                    ui.label(RichText::new(format!("{} m³/hour · {:.1} units/minute", thousands(res.m3h.round() as u64), u / 60.0)).color(MUTED));
                }
                _ => {
                    ui.label(RichText::new(thousands(res.m3h.round() as u64)).font(font_bold(38.0)).color(GOLD));
                    ui.label("m³ per hour");
                    let mut sub = format!("{} m³/minute", thousands((res.m3h / 60.0).round() as u64));
                    if let Some(u) = res.units_h {
                        sub.push_str(&format!(" · {} units/hour", thousands(u.round() as u64)));
                    }
                    ui.label(RichText::new(sub).color(MUTED));
                }
            }
            if target.is_none() {
                ui.label(RichText::new("Pick what's being mined: crystals, compression and units depend on it.").font(font(11.5)).color(ATTENTION));
            }
        });
        if kind != Some(Kind::Gas) && res.m3h > 0.0 {
            panel(ui, |ui| {
                ui.label(RichText::new("Critical successes").font(font_bold(13.5)));
                row(ui, "Chance per cycle", &format!("{:.2}%", res.crit_chance * 100.0), SUCCESS);
                row(ui, "Bonus on a crit", &format!("+{:.0}%", res.crit_bonus * 100.0), SUCCESS);
                row(ui, "Expected extra yield", &format!("+{:.2}%", res.crit_chance * res.crit_bonus * 100.0), SUCCESS);
            });
            panel(ui, |ui| {
                ui.label(RichText::new("Residue").font(font_bold(13.5)));
                row(ui, "Chance per cycle", &format!("{:.1}%", res.residue_chance * 100.0), ATTENTION);
                row(ui, "Lost from the rock", &format!("{:.1}% of yield", res.residue_lost * 100.0), ATTENTION);
            });
        }
        panel(ui, |ui| {
            ui.label(RichText::new("Boosts in use").font(font_bold(13.5)));
            if res.boosters.is_empty() {
                ui.label(RichText::new("No booster: give a pilot a fit with mining bursts").color(ATTENTION));
            } else {
                let from: Vec<String> = res
                    .boosters
                    .iter()
                    .map(|&b| {
                        let hull = res.ships[b].fit.as_ref().map_or_else(String::new, |f| d.name(f.ship));
                        format!("{}'s {hull}", pilot_name(&sh.accounts, &self.hypos, fleet_ships[b].pilot))
                    })
                    .collect();
                ui.label(RichText::new(format!("From {} · the strongest of each applies", from.join(" and "))).font(font(12.0)).color(MUTED));
                for (name, v) in &res.buffs {
                    row(ui, name, &format!("{}{:.1}%", if *v >= 0.0 { "+" } else { "−" }, v.abs()), TEXT);
                }
            }
        });
        panel(ui, |ui| {
            ui.label(RichText::new("Hauling").font(font_bold(13.5)));
            let mut any = false;
            for (s, r) in fleet_ships.iter().zip(&res.ships) {
                if r.role != Some(Role::Hauler) {
                    continue;
                }
                any = true;
                let hull = r.fit.as_ref().map_or_else(String::new, |f| d.name(f.ship));
                let fill = r.fill.map_or("—".to_string(), |f| format!("full in {}", hm(f.0)));
                row(ui, &format!("{} · {hull}", pilot_name(&sh.accounts, &self.hypos, s.pilot)), &fill, role_colour(Role::Hauler));
                if let (Some((_, raw)), Some(_)) = (r.fill, res.compress) {
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        ui.label(RichText::new(format!("uncompressed: {}", hm(raw))).font(font(11.5)).color(MISSING));
                    });
                }
            }
            if !any {
                ui.label(RichText::new("No haulers. Give a pilot a hauling fit to see fill times.").color(MUTED));
            }
            if res.can_compress {
                let on = self.fleets[fi].compress;
                ui.separator();
                ui.horizontal(|ui| {
                    let text = match (res.compress, kind) {
                        (Some((ratio, _, _)), Some(k)) => format!("Compressing: {} ÷{:.0}", k.label(), 1.0 / ratio),
                        _ => "Not compressing".into(),
                    };
                    ui.label(RichText::new(text).font(font(12.5)).color(if on { SUCCESS } else { MUTED }));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button(if on { "Turn off" } else { "Turn on" }).clicked() {
                            self.fleets[fi].compress = !on;
                            self.fleets_changed = true;
                        }
                    });
                });
                if let Some((_, by, m)) = res.compress {
                    let who = pilot_name(&sh.accounts, &self.hypos, fleet_ships[by].pilot);
                    ui.label(RichText::new(format!("{who}'s {}", d.name(m))).font(font(11.5)).color(MUTED));
                }
            } else if any && target.is_some() {
                ui.label(
                    RichText::new("No compressor for this in the fleet (with its industrial core on): fill times are uncompressed.")
                        .font(font(11.5))
                        .color(MUTED),
                );
            }
        });
        let guards = res.ships.iter().filter(|r| r.role == Some(Role::Guard)).count();
        panel(ui, |ui| {
            ui.label(RichText::new("Guards").font(font_bold(13.5)));
            let t =
                if guards == 0 { "None on the board.".to_string() } else { format!("{guards} on the board. Planning only: guards don't change the output.") };
            ui.label(RichText::new(t).color(MUTED));
        });
        self.site_link(ui, sh, d, fi);
    }
}

/// Each pilot's skills: a character's synced ones (None if not synced), a hypothetical pilot's, or all V.
pub(crate) fn pilots<'a>(d: &'a DogmaData, sh: &Shared, hypos: &[Hypo]) -> impl Fn(PilotRef) -> Option<Pilot> + 'a {
    let skills = sh.skills.clone();
    let implants = sh.implants.clone();
    let hypos = hypos.to_vec();
    move |p: PilotRef| match p {
        PilotRef::AllV => Some(d.pilot_all(5)),
        PilotRef::Hypo(id) => Some(hypos.iter().find(|h| h.id == id).map_or_else(|| d.pilot_all(5), |h| h.pilot(d))),
        PilotRef::Character(id) => skills.get(&id).map(|s| Pilot {
            skills: s.levels.iter().map(|(k, v)| (*k, *v)).collect(),
            implants: implants.get(&id).cloned().unwrap_or_default(),
        }),
    }
}

/// A pilot's name: the character's, the hypothetical pilot's, or "All V pilot".
pub(crate) fn pilot_name(accounts: &[tetherworks_core::esi::Account], hypos: &[Hypo], p: PilotRef) -> String {
    match p {
        PilotRef::AllV => crate::pilots::ALL_V_NAME.into(),
        PilotRef::Hypo(id) => hypos.iter().find(|h| h.id == id).map_or_else(|| "Removed pilot".into(), |h| h.name.clone()),
        PilotRef::Character(id) => accounts.iter().find(|a| a.character_id == id).map_or_else(|| "Unknown character".into(), |a| a.name.clone()),
    }
}

/// What a pilot card's right-click menu (or + Add) asks for.
#[derive(Clone, Copy, Debug)]
enum PilotAct {
    Add,
    Rename(u64),
    Edit(u64),
    Duplicate(u64),
    Delete(u64),
}

/// Where to pan so the fleet sits in the middle of the board.
fn centred(f: &Fleet, size: Vec2) -> Vec2 {
    if f.ships.is_empty() {
        return size / 2.0 - cell_centre(0, 0) - vec2(0.0, CH);
    }
    let pts: Vec<Vec2> = f.ships.iter().map(|s| cell_centre(s.c, s.r)).collect();
    let min = pts.iter().fold(vec2(f32::MAX, f32::MAX), |a, p| a.min(*p));
    let max = pts.iter().fold(vec2(f32::MIN, f32::MIN), |a, p| a.max(*p));
    size / 2.0 - (min + max) / 2.0
}

/// "1,778 m³/h", or "40 u/h" for ice.
fn rate_text(res: &FleetResult, m3h: f64) -> String {
    match res.units_h.filter(|_| res.m3h > 0.0) {
        Some(u) if res.m3h > 0.0 && u / res.m3h < 0.01 => format!("{} u/h", thousands((m3h * u / res.m3h).round() as u64)),
        _ => format!("{} m³/h", short(m3h)),
    }
}

/// 950, 12.3K, 204K, 1.25M: short enough to sit under a ship.
fn short(v: f64) -> String {
    if v >= 1e6 {
        format!("{:.2}M", v / 1e6)
    } else if v >= 1e5 {
        format!("{:.0}K", v / 1e3)
    } else if v >= 1e4 {
        format!("{:.1}K", v / 1e3)
    } else {
        thousands(v.round() as u64)
    }
}

fn trim(v: f64) -> String {
    let s = if v >= 100.0 { format!("{v:.1}") } else { format!("{v:.2}") };
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A harvester beam from a ship to a rock: dashes flowing towards the ship, drawn only between the two.
/// (Our own dashes: epaint's offset dashes ran past the end of the line as the offset grew.)
fn beam(p: &egui::Painter, from: Pos2, to: Pos2, anim: f32) {
    const DASH: f32 = 5.0;
    const STEP: f32 = 14.0;
    let len = from.distance(to);
    if len < 1.0 {
        return;
    }
    let dir = (from - to) / len;
    let stroke = Stroke::new(1.4, Color32::from_rgb(0x9f, 0xd6, 0xff).gamma_multiply(0.5));
    let mut t = anim.rem_euclid(STEP) - STEP;
    while t < len {
        let (a, b) = (t.max(0.0), (t + DASH).min(len));
        if b > a {
            p.line_segment([to + dir * a, to + dir * b], stroke);
        }
        t += STEP;
    }
}

/// Name and result under a ship, on a faint backing, cut to the cell.
fn label_pair(p: &egui::Painter, top: Pos2, name: &str, sub: &str, col: Color32) {
    let name = elide(p, name, font(12.0), LABEL_W);
    let sub = elide(p, sub, font(11.0), LABEL_W);
    let g1 = p.layout_no_wrap(name, font(12.0), TEXT);
    let g2 = p.layout_no_wrap(sub, font(11.0), col);
    let w = g1.size().x.max(g2.size().x) + 10.0;
    let h = g1.size().y + g2.size().y + 2.0;
    let r = Rect::from_min_size(pos2(top.x - w / 2.0, top.y), vec2(w, h));
    p.rect_filled(r, 6.0, Color32::from_rgba_unmultiplied(15, 14, 13, 185));
    p.galley(pos2(top.x - g1.size().x / 2.0, top.y + 1.0), g1, TEXT);
    p.galley(pos2(top.x - g2.size().x / 2.0, top.y + 1.0 + h / 2.0 - 1.0), g2, col);
}

fn dashed_row(ui: &mut Ui, text: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    let hover = resp.hovered();
    let p = ui.painter();
    let pts = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
    p.extend(Shape::dashed_line(&pts, Stroke::new(1.0, if hover { GOLD_PALE } else { Color32::from_rgb(0x4a, 0x45, 0x40) }), 4.0, 4.0));
    p.text(pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, text, font(13.0), if hover { GOLD_PALE } else { MUTED });
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A card in the current card style, full width.
pub(crate) fn panel(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    panel_min(ui, 0.0, body);
}

/// A card at least `min_height` tall inside. Returns the height its content needed, so cards in a
/// row can be made the same height next frame.
pub(crate) fn panel_min(ui: &mut Ui, min_height: f32, body: impl FnOnce(&mut Ui)) -> f32 {
    let natural = card_frame(ui, CHARCOAL, Stroke::new(1.0, BORDER), egui::Margin::symmetric(16, 12), min_height, |ui| {
        ui.set_width(ui.available_width());
        let top = ui.cursor().top();
        body(ui);
        ui.cursor().top() - top
    })
    .inner;
    ui.add_space(10.0);
    natural
}

pub(crate) fn row(ui: &mut Ui, left: &str, right: &str, col: Color32) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(left).color(MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(right).color(col));
        });
    });
}

// ------------------------------------------------------------------- Missing skill requirements

/// Darker terracotta ground for the requirements box and its hover.
const WARN_BG: Color32 = Color32::from_rgb(0x2c, 0x1d, 0x19);
const WARN_HOVER: Color32 = Color32::from_rgb(0x3a, 0x26, 0x22);
const PILL_BG: Color32 = Color32::from_rgb(0x1d, 0x15, 0x13);
/// Trained levels in a skill row (EVE's light grey squares).
const TRAINED: Color32 = Color32::from_rgb(0xcf, 0xc8, 0xbe);
const UNTRAINED_EDGE: Color32 = Color32::from_rgb(0x5a, 0x52, 0x49);

/// The terracotta "!" on an avatar or a ship glyph; `ring` is the ground behind it.
fn warn_badge(p: &egui::Painter, c: Pos2, ring: Color32) {
    p.circle_filled(c, 8.0, ring);
    p.circle_filled(c, 6.5, ATTENTION);
    p.text(c + vec2(0.0, 0.5), Align2::CENTER_CENTER, "!", font_bold(10.0), GROUND);
}

/// The "Missing requirements" pill.
fn missing_pill(ui: &mut Ui) {
    let g = ui.painter().layout_no_wrap("Missing requirements".into(), font_bold(11.0), ATTENTION);
    let (r, _) = ui.allocate_exact_size(g.size() + vec2(16.0, 4.0), Sense::hover());
    let p = ui.painter();
    p.rect(r, r.height() / 2.0, PILL_BG, Stroke::new(1.0, ATTENTION.gamma_multiply(0.55)), egui::StrokeKind::Inside);
    p.galley(r.center() - g.size() / 2.0, g, ATTENTION);
}

/// One missing skill in EVE's style: five squares (grey = trained, terracotta = still needed,
/// outlined = the rest) and the skill with the level needed. With `hover_bg` (the ship card) the row
/// fills the width, lights up on hover, and a name too long for it fades out and slides on hover.
/// Returns the row and whether its name is cut.
fn skill_row(ui: &mut Ui, d: &DogmaData, m: &Missing, hover_bg: bool, test: bool) -> (egui::Response, bool) {
    const SQ: f32 = 9.0;
    const GAP: f32 = 2.0;
    let label = format!("{} {}", d.name(m.skill), tetherworks_core::map::roman(m.need));
    let g = ui.painter().layout_no_wrap(label.clone(), font(12.0), TRAINED);
    let squares = 5.0 * SQ + 4.0 * GAP;
    let w = if hover_bg { ui.available_width() } else { 4.0 + squares + 8.0 + g.size().x + 4.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(w, g.size().y.max(SQ) + 6.0), Sense::hover());
    let p = ui.painter();
    if hover_bg && resp.hovered() {
        p.rect_filled(r, 5.0, WARN_HOVER);
    }
    for lvl in 1..=5u8 {
        let x = r.left() + 4.0 + (lvl - 1) as f32 * (SQ + GAP);
        let sq = Rect::from_min_size(pos2(x, r.center().y - SQ / 2.0), Vec2::splat(SQ));
        if lvl <= m.has {
            p.rect_filled(sq, 0.0, TRAINED);
        } else if lvl <= m.need {
            p.rect_filled(sq, 0.0, ATTENTION);
        } else {
            p.rect_stroke(sq, 0.0, Stroke::new(1.0, UNTRAINED_EDGE), egui::StrokeKind::Inside);
        }
    }
    let text_left = r.left() + 4.0 + squares + 8.0;
    if !hover_bg {
        p.galley(pos2(text_left, r.center().y - g.size().y / 2.0), g, TRAINED);
        return (resp, false);
    }
    let area = Rect::from_min_max(pos2(text_left, r.top()), pos2(r.right() - 4.0, r.bottom()));
    let bg = if resp.hovered() { WARN_HOVER } else { WARN_BG };
    let cut = marquee(ui, p, area, &label, font(12.0), TRAINED, bg, resp.hovered(), resp.id, test);
    (resp, cut)
}

/// Hover over a pilot card: name and the pill on one line, then the skills (not what they're for).
fn missing_tip(ui: &mut Ui, d: &DogmaData, name: &str, missing: &[Missing]) {
    ui.spacing_mut().item_spacing.y = 2.0;
    ui.horizontal(|ui| {
        ui.label(RichText::new(name).font(font_bold(13.0)).color(TEXT));
        ui.add_space(4.0);
        missing_pill(ui);
    });
    ui.add_space(2.0);
    for m in missing {
        skill_row(ui, d, m, false, false);
    }
}

/// The ship card's box: the pill, a row per missing skill (hover = the items needing it), and a note
/// that the ship still counts.
fn missing_box(ui: &mut Ui, d: &DogmaData, missing: &[Missing], test: bool) {
    let edge = Stroke::new(1.0, ATTENTION.gamma_multiply(0.45));
    let frame = egui::Frame::new().fill(WARN_BG).stroke(edge).corner_radius(frame_radius(8)).inner_margin(egui::Margin::same(8));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 3.0;
        missing_pill(ui);
        ui.add_space(2.0);
        for m in missing {
            let (row, cut) = skill_row(ui, d, m, true, test);
            row.on_hover_ui(|ui| {
                // the whole name too, when it's cut and isn't sliding
                if cut && !animations() {
                    ui.label(RichText::new(format!("{} {}", d.name(m.skill), tetherworks_core::map::roman(m.need))).font(font_bold(12.0)).color(TEXT));
                }
                ui.label(RichText::new("Needed for").font(font(11.5)).color(MUTED));
                for &t in &m.items {
                    ui.label(RichText::new(d.name(t)).font(font(12.0)).color(TEXT));
                }
            });
        }
        ui.add_space(2.0);
        ui.label(RichText::new("Still counted in the fleet's numbers, as if trained.").font(font(11.0)).color(MUTED));
    });
}

// ------------------------------------------------------------------- Implants

/// The ship card's implants line: names in a row (hover: one per line with its slot). A character
/// whose login predates the implants permission is asked to log in again.
fn implants_line(ui: &mut Ui, sh: &Shared, d: &DogmaData, pilot: PilotRef, implants: &[u32]) {
    let old_login = match pilot {
        PilotRef::Character(id) => {
            sh.accounts.iter().any(|a| a.character_id == id && a.missing_scopes.iter().any(|s| s == tetherworks_core::esi::SCOPE_IMPLANTS))
        }
        _ => false,
    };
    let mut sorted: Vec<(u8, u32)> = implants.iter().map(|t| (d.implant_slot(*t).unwrap_or(0), *t)).collect();
    sorted.sort();
    let mining = crate::pilots::mining_implant_set(d);
    let is_mining = |t: &u32| mining.contains(t);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    let p = ui.painter();
    shape_fill(p, r, 6.0, CUT_SMALL, Color32::from_rgb(0x26, 0x23, 0x21));
    let lead = p.text(pos2(r.left() + 6.0, r.center().y), Align2::LEFT_CENTER, "Implants", font_bold(12.0), GOLD_PALE);
    let room = r.right() - lead.right() - 14.0;
    // mining implants first, in gold, so a cut-off line still shows them; the rest muted
    let mut job = egui::text::LayoutJob::default();
    let mut add = |text: &str, colour: Color32| job.append(text, 0.0, egui::TextFormat::simple(font(12.0), colour));
    if old_login {
        add("log in again to read them", GOLD);
    } else if sorted.is_empty() {
        add("none", MUTED);
    } else {
        let names = |m: bool| -> Vec<String> { sorted.iter().filter(|(_, t)| is_mining(t) == m).map(|(_, t)| d.name(*t)).collect() };
        let (gold, rest) = (names(true), names(false));
        add(&gold.join(", "), GOLD);
        if !gold.is_empty() && !rest.is_empty() {
            add(", ", MUTED);
        }
        add(&rest.join(", "), MUTED);
    }
    job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('\u{2026}') };
    let g = p.layout_job(job);
    p.galley(pos2(lead.right() + 6.0, r.center().y - g.size().y / 2.0), g, TEXT);
    if old_login || sorted.is_empty() {
        return;
    }
    resp.on_hover_ui(|ui| {
        let from = if matches!(pilot, PilotRef::Character(_)) { "Active clone, as of the last sync" } else { "Set in the pilot's skill editor" };
        ui.label(RichText::new(from).font(font(11.5)).color(MUTED));
        for (slot, t) in &sorted {
            let colour = if is_mining(t) { GOLD } else { TEXT };
            ui.label(RichText::new(format!("Slot {slot} \u{b7} {}", d.name(*t))).font(font(12.0)).color(colour));
        }
    });
}
