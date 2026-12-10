//! Fleet Planner: mining fleet output from fits, skills and pilots.
//!
//! 0.9.0, being built: the Fits screen (library, EFT paste, building a fit, roles) and the fleet board.
//! Clear a site comes next; its tab says so for now.

mod board;
pub mod eft;
pub mod fits;
pub mod fleets;
pub mod pilots;
mod pilot_editor;
pub mod site;
mod site_tab;

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{self, Align, Align2, Color32, CursorIcon, Layout, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use tetherworks_core::dogma::{Calc, DogmaData, Module, Slot};
use tetherworks_core::gamedata::{atomic_write, load_or_set_aside};
use tetherworks_core::settings::Settings;
use tetherworks_core::shared::{Request, Shared};
use tetherworks_core::theme::*;
use tetherworks_core::tool::{Feature, Icon, Stage, Summary, Tone, Tool};
use tetherworks_core::widgets::*;

use fits::{FITS_FILE, Role, SavedFit};
use fleets::{FLEETS_FILE, Fleet, FleetResult, PilotRef};
use site::{SITE_FILE, Scan, SiteResult, SiteSave};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Fleets,
    Fits,
    Clear,
}

impl Tab {
    const ALL: [Tab; 3] = [Tab::Fleets, Tab::Fits, Tab::Clear];

    fn label(self) -> &'static str {
        match self {
            Tab::Fleets => "Fleets",
            Tab::Fits => "Fits",
            Tab::Clear => "Clear a site",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Tab::Fleets => "fleets",
            Tab::Fits => "fits",
            Tab::Clear => "clear",
        }
    }

    fn from_key(s: &str) -> Option<Tab> {
        Tab::ALL.into_iter().find(|t| t.key() == s)
    }
}

/// The "Add a fit" panel.
#[derive(Clone, Debug, PartialEq)]
enum Add {
    Paste { text: String },
    Build { search: String },
}

/// What the item picker adds to the open fit.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Module(Slot),
    Drone,
}

enum Dialog {
    None,
    Pick { target: Target, search: String, focus: bool },
}

/// What the Fits screen shows about a fit, worked out once (all-V pilot where skills matter).
#[derive(Clone, Debug)]
struct Facts {
    role: Role,
    why: String,
    limits: Vec<String>,
    holds: Vec<(&'static str, f64)>,
}

pub struct FleetTool {
    dir: std::path::PathBuf,
    fits: Vec<SavedFit>,
    next_id: u64,
    tab: Tab,
    sel: Option<u64>,
    search: String,
    add: Option<Add>,
    dialog: Dialog,
    /// Worked out per fit (cleared whenever a fit changes).
    facts: HashMap<u64, Facts>,
    confirm_delete: Option<u64>,
    changed: bool,
    settings_dirty: bool,
    /// Bumped whenever a fit changes, so fleets work out again.
    fits_gen: u64,
    // Fleets tab
    fleets: Vec<Fleet>,
    fleet_sel: Option<u64>,
    ship_sel: Option<u64>,
    /// Board pan per fleet (not saved: a fleet opens centred).
    pans: HashMap<u64, egui::Vec2>,
    drag: Option<board::Drag>,
    pick: Option<PilotRef>,
    work_open: bool,
    editing: Option<board::Editing>,
    cache: Option<(String, FleetResult)>,
    /// The hub tile's best fully-flyable fleet, worked out again only when something changes.
    best: std::sync::Mutex<Option<(String, BestFleet)>>,
    target_search: String,
    confirm_delete_fleet: Option<u64>,
    fleets_changed: bool,
    // Hypothetical pilots
    hypos: Vec<pilots::Hypo>,
    hypos_changed: bool,
    /// Bumped whenever a pilot's skills change, so fleets work out again.
    hypos_gen: u64,
    /// A pilot's name being typed over in the sidebar: (pilot, text).
    renaming: Option<(u64, String)>,
    pilot_edit: Option<pilot_editor::PilotEdit>,
    // Clear a site
    site: SiteSave,
    site_changed: bool,
    site_scan: Option<(String, Scan)>,
    site_cache: Vec<(String, SiteResult)>,
}

/// Matches shown at once in the item picker; typing narrows it down.
const PICK_LIMIT: usize = 200;
const LIBRARY_W: f32 = 300.0;

/// Role colours, as on the fleet board (shape tells roles apart too).
pub(crate) fn role_colour(r: Role) -> Color32 {
    match r {
        Role::Booster => GOLD,
        Role::Miner => TEXT,
        Role::Hauler => Color32::from_rgb(0x9f, 0xb4, 0xc7),
        Role::Guard => Color32::from_rgb(0xb7, 0xa9, 0xd6),
    }
}

impl FleetTool {
    pub fn new(sh: &Shared) -> Self {
        let dir = sh.dir.clone();
        // fits are the user's work: an unreadable file is set aside, never overwritten
        let mut fits: Vec<SavedFit> = load_or_set_aside(&dir.join(FITS_FILE)).unwrap_or_default();
        // fits saved before charges were chosen: bursts get their charges (saved with the next change)
        for f in &mut fits {
            fits::settle(&sh.dogma, &mut f.fit);
        }
        let next_id = fits.iter().map(|f| f.id).max().unwrap_or(0) + 1;
        let mut fleets: Vec<Fleet> = load_or_set_aside(&dir.join(FLEETS_FILE)).unwrap_or_default();
        let saved_hypos: Option<Vec<pilots::Hypo>> = load_or_set_aside(&dir.join(pilots::PILOTS_FILE));
        let first_run = saved_hypos.is_none() && !dir.join(pilots::PILOTS_FILE).exists();
        let mut hypos = saved_hypos.unwrap_or_default();
        let (hypos_changed, fleets_moved) = pilots::settle(&mut hypos, first_run, &mut fleets);
        let site: SiteSave = load_or_set_aside(&dir.join(SITE_FILE)).unwrap_or_default();
        let fleet_sel = sh.settings.get::<u64>("fleet_fleet").filter(|id| fleets.iter().any(|f| f.id == *id)).or_else(|| fleets.first().map(|f| f.id));
        let sel = sh.settings.get::<u64>("fleet_fit").filter(|id| fits.iter().any(|f| f.id == *id)).or_else(|| fits.first().map(|f| f.id));
        let mut tool = Self {
            dir,
            fits,
            next_id,
            tab: sh.settings.get::<String>("fleet_tab").as_deref().and_then(Tab::from_key).unwrap_or(Tab::Fits),
            sel,
            search: String::new(),
            add: None,
            dialog: Dialog::None,
            facts: HashMap::new(),
            confirm_delete: None,
            changed: false,
            settings_dirty: false,
            fits_gen: 0,
            fleets,
            fleet_sel,
            // screenshot runs: BPO_TEST_SHIP=<ship id> opens that ship's card
            ship_sel: if sh.test { std::env::var("BPO_TEST_SHIP").ok().and_then(|v| v.parse().ok()) } else { None },
            pans: HashMap::new(),
            drag: None,
            pick: None,
            work_open: sh.settings.get::<bool>("fleet_working").unwrap_or(false),
            editing: None,
            cache: None,
            best: std::sync::Mutex::new(None),
            target_search: String::new(),
            confirm_delete_fleet: None,
            fleets_changed: fleets_moved,
            hypos,
            hypos_changed,
            hypos_gen: 0,
            renaming: None,
            pilot_edit: None,
            site,
            site_changed: false,
            site_scan: None,
            site_cache: vec![],
        };
        tool.test_hooks(sh);
        tool
    }

    fn save_site(&self) {
        if let Ok(json) = serde_json::to_vec_pretty(&self.site) {
            let _ = atomic_write(&self.dir.join(SITE_FILE), &json);
        }
    }

    /// Screenshot runs: open the pilot editor named by BPO_TEST_PILOTEDIT.
    fn test_hooks(&mut self, sh: &Shared) {
        if !sh.test {
            return;
        }
        if let Some(id) = std::env::var("BPO_TEST_PILOTEDIT").ok().and_then(|v| v.parse::<u64>().ok())
            && let Some(h) = self.hypos.iter().find(|h| h.id == id)
        {
            self.pilot_edit = Some(pilot_editor::PilotEdit::new(h, &sh.dogma, &self.fits));
        }
    }

    fn save_hypos(&self) {
        if let Ok(json) = serde_json::to_vec_pretty(&self.hypos) {
            let _ = atomic_write(&self.dir.join(pilots::PILOTS_FILE), &json);
        }
    }

    fn save_fleets(&self) {
        if let Ok(json) = serde_json::to_vec_pretty(&self.fleets) {
            let _ = atomic_write(&self.dir.join(FLEETS_FILE), &json);
        }
    }

    /// New bursts get a charge; crystals never stay on modules (the planner picks one for the ore).
    fn settle_fits(&mut self, d: &DogmaData) {
        for f in &mut self.fits {
            fits::settle(d, &mut f.fit);
        }
    }

    fn save_fits(&self) {
        if let Ok(json) = serde_json::to_vec_pretty(&self.fits) {
            let _ = atomic_write(&self.dir.join(FITS_FILE), &json);
        }
    }

    fn facts(&mut self, d: &DogmaData, i: usize) -> &Facts {
        let f = &self.fits[i];
        self.facts.entry(f.id).or_insert_with(|| {
            let (role, why) = fits::detect(d, &f.fit);
            Facts { role, why, limits: limits(d, f), holds: fits::holds(d, &f.fit) }
        })
    }

    fn role(&mut self, d: &DogmaData, i: usize) -> Role {
        match self.fits[i].role {
            Some(r) => r,
            None => self.facts(d, i).role,
        }
    }

    fn select(&mut self, id: Option<u64>) {
        self.sel = id;
        self.add = None;
        self.confirm_delete = None;
        self.settings_dirty = true;
    }

    fn add_fit(&mut self, name: String, fit: tetherworks_core::dogma::Fit) {
        let id = self.next_id;
        self.next_id += 1;
        self.fits.push(SavedFit { id, name, fit, role: None });
        self.select(Some(id));
        self.changed = true;
    }

    fn header(&mut self, ui: &mut Ui, sh: &mut Shared) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if home_button(ui).on_hover_text("Back to the hub (Ctrl+H)").clicked() {
                sh.requests.push(Request::Home);
            }
            ui.label(RichText::new("›").font(font_bold(22.0)).color(MUTED));
            ui.label(RichText::new("Fleet Planner").font(font_bold(26.0)));
            if tetherworks_core::tool::stage(&*self, sh) == Stage::Beta {
                ui.add_space(4.0);
                beta_pill(ui);
            }
        });
        ui.add_space(4.0);
    }

    /// Fleets · Fits · Clear a site, with a gold underline on the open tab.
    fn tabs(&mut self, ui: &mut Ui) {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
        ui.painter().line_segment([row.left_bottom(), row.right_bottom()], Stroke::new(1.0, BORDER));
        let mut x = row.left();
        for t in Tab::ALL {
            let count = match t {
                Tab::Fits => Some(self.fits.len()),
                Tab::Fleets => Some(self.fleets.len()),
                Tab::Clear => None,
            };
            let name = ui.painter().layout_no_wrap(t.label().to_string(), font_bold(14.5), TEXT);
            let n = count.map(|c| ui.painter().layout_no_wrap(c.to_string(), font(12.5), MUTED));
            let w = 32.0 + name.size().x + n.as_ref().map_or(0.0, |n| n.size().x + 7.0);
            let r = Rect::from_min_max(pos2(x, row.top()), pos2(x + w, row.bottom()));
            let resp = ui.interact(r, ui.scope_id().with(("fleet_tab", t.key())), Sense::click());
            let on = self.tab == t;
            let c = if on || resp.hovered() { TEXT } else { MUTED };
            let nw = name.size().x;
            ui.painter().galley(pos2(r.left() + 16.0, r.center().y - name.size().y / 2.0), name, c);
            if let Some(n) = n {
                ui.painter().galley(pos2(r.left() + 23.0 + nw, r.center().y - n.size().y / 2.0 + 1.0), n, MUTED);
            }
            if on {
                ui.painter().rect_filled(Rect::from_min_max(pos2(r.left() + 12.0, r.bottom() - 2.0), pos2(r.right() - 12.0, r.bottom())), 0.0, GOLD);
            }
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if resp.clicked() && !on {
                self.tab = t;
                self.settings_dirty = true;
            }
            x += w + 4.0;
        }
        ui.add_space(16.0);
    }

    // ------------------------------------------------------------------------------------- Fits tab

    fn fits_tab(&mut self, ui: &mut Ui, d: &DogmaData) {
        let h = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(vec2(LIBRARY_W, h), Layout::top_down(Align::Min), |ui| {
                ui.set_width(LIBRARY_W);
                self.library(ui, d);
            });
            ui.add_space(18.0);
            ui.allocate_ui_with_layout(vec2(ui.available_width(), h), Layout::top_down(Align::Min), |ui| {
                egui::ScrollArea::vertical().id_salt("fleet_fit_view").auto_shrink([false, false]).show(ui, |ui| {
                    if self.add.is_some() {
                        self.add_panel(ui, d);
                    } else if let Some(i) = self.sel.and_then(|id| self.fits.iter().position(|f| f.id == id)) {
                        self.fit_view(ui, d, i);
                    } else {
                        ui.add_space(50.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("No fits yet").font(font_bold(16.0)));
                            ui.label(RichText::new("Paste a fit from EVE or build one here. Each fit's role puts it on the fleet board.").color(MUTED));
                            ui.add_space(10.0);
                            if shaped_button(ui, "Add a fit", true, 32.0).clicked() {
                                self.add = Some(Add::Paste { text: String::new() });
                            }
                        });
                    }
                });
            });
        });
    }

    /// The saved fits: search, Add a fit, then a card per fit with its hull and role.
    fn library(&mut self, ui: &mut Ui, d: &DogmaData) {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search fits or hulls").desired_width(LIBRARY_W - 104.0));
            if shaped_button(ui, "+ Add a fit", self.add.is_some(), 28.0).clicked() {
                self.add = Some(Add::Paste { text: String::new() });
                self.confirm_delete = None;
            }
        });
        ui.add_space(10.0);
        let q = self.search.trim().to_lowercase();
        let mut order: Vec<usize> = (0..self.fits.len()).collect();
        order.sort_by_cached_key(|&i| (d.name(self.fits[i].fit.ship), self.fits[i].name.to_lowercase()));
        let mut clicked = None;
        egui::ScrollArea::vertical().id_salt("fleet_library").auto_shrink([false, false]).show(ui, |ui| {
            for i in order {
                let hull = d.name(self.fits[i].fit.ship);
                if !q.is_empty() && !self.fits[i].name.to_lowercase().contains(&q) && !hull.to_lowercase().contains(&q) {
                    continue;
                }
                let role = self.role(d, i);
                let f = &self.fits[i];
                let on = self.sel == Some(f.id) && self.add.is_none();
                let (r, resp) = ui.allocate_exact_size(vec2(LIBRARY_W, 54.0), Sense::click());
                let p = ui.painter();
                let border = if on {
                    GOLD
                } else if resp.hovered() {
                    GOLD_PALE
                } else {
                    BORDER
                };
                shape(p, r, 8.0, CUT_SMALL, if on { SLOT_GOLD } else { CHARCOAL }, Stroke::new(1.0, border));
                let name = if f.name.is_empty() { "Unnamed fit" } else { &f.name };
                p.text(pos2(r.left() + 14.0, r.top() + 17.0), Align2::LEFT_CENTER, elide(p, name, font_bold(14.0), LIBRARY_W - 110.0), font_bold(14.0), TEXT);
                p.text(pos2(r.left() + 14.0, r.top() + 37.0), Align2::LEFT_CENTER, elide(p, &hull, font(12.0), LIBRARY_W - 110.0), font(12.0), MUTED);
                role_chip(p, pos2(r.right() - 12.0, r.center().y), role, f.role.is_some());
                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    clicked = Some(f.id);
                }
                ui.add_space(6.0);
            }
        });
        if let Some(id) = clicked {
            self.select(Some(id));
        }
    }

    // --------------------------------------------------------------------------------- Add a fit

    fn add_panel(&mut self, ui: &mut Ui, d: &DogmaData) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Add a fit").font(font_bold(20.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if shaped_button(ui, "Cancel", false, 28.0).clicked() {
                    self.add = None;
                }
            });
        });
        ui.add_space(8.0);
        let pasting = matches!(self.add, Some(Add::Paste { .. }));
        ui.horizontal(|ui| {
            if shaped_button(ui, "Paste EFT", pasting, 30.0).clicked() && !pasting {
                self.add = Some(Add::Paste { text: String::new() });
            }
            if shaped_button(ui, "Build in the app", !pasting, 30.0).clicked() && pasting {
                self.add = Some(Add::Build { search: String::new() });
            }
        });
        ui.add_space(12.0);
        let mut new_fit = None;
        match &mut self.add {
            Some(Add::Paste { text }) => {
                ui.label(
                    RichText::new("In EVE, open the fitting window and use Copy to clipboard (or Copy from any fitting tool), then paste here.").color(MUTED),
                );
                ui.add_space(6.0);
                ui.add(
                    egui::TextEdit::multiline(text)
                        .font(egui::TextStyle::Monospace)
                        .desired_rows(14)
                        .desired_width(f32::INFINITY)
                        .hint_text("[Hulk, Meteor Gnasher]\nMining Laser Upgrade II\n…"),
                );
                ui.add_space(8.0);
                if !text.trim().is_empty() {
                    match eft::read(d, text) {
                        Err(e) => {
                            ui.label(RichText::new(e.message()).color(ATTENTION));
                        }
                        Ok(r) => {
                            let all = r.read == r.lines;
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("{} of {} lines read", r.read, r.lines)).font(font_bold(13.5)).color(if all {
                                    SUCCESS
                                } else {
                                    GOLD_PALE
                                }));
                                ui.label(
                                    RichText::new(format!("· {} · {}", d.name(r.fit.ship), if r.name.is_empty() { "no name" } else { &r.name })).color(MUTED),
                                );
                                let (role, why) = fits::detect(d, &r.fit);
                                ui.label(RichText::new(format!("· {} ({why})", role.label())).color(role_colour(role)));
                            });
                            if !r.unknown.is_empty() {
                                ui.add_space(4.0);
                                ui.label(RichText::new("Not in the game data, so left out:").color(ATTENTION));
                                for l in &r.unknown {
                                    ui.label(RichText::new(format!("   {l}")).font(egui::FontId::monospace(12.5)).color(ATTENTION));
                                }
                            }
                            ui.add_space(10.0);
                            if shaped_button(ui, "Save fit", true, 32.0).clicked() {
                                let name = if r.name.is_empty() { d.name(r.fit.ship) } else { r.name.clone() };
                                new_fit = Some((name, r.fit));
                            }
                        }
                    }
                }
            }
            Some(Add::Build { search }) => {
                ui.label(RichText::new("Pick a hull, then fill its slots.").color(MUTED));
                ui.add_space(6.0);
                ui.add(egui::TextEdit::singleline(search).hint_text("Search hulls, e.g. Hulk, Porpoise, Miasmos").desired_width(360.0));
                ui.add_space(8.0);
                let q = search.trim().to_lowercase();
                let mut ships = d.of_category("Ship");
                ships.retain(|&s| q.is_empty() || d.name(s).to_lowercase().contains(&q) || d.group_name(s).to_lowercase().contains(&q));
                ships.sort_by_cached_key(|&s| (d.group_name(s).to_string(), d.name(s)));
                let shown = ships.len().min(PICK_LIMIT);
                let mut last = "";
                for &s in &ships[..shown] {
                    let g = d.group_name(s);
                    if g != last {
                        last = g;
                        ui.add_space(4.0);
                        ui.label(RichText::new(g).font(font_bold(11.5)).color(GOLD_PALE));
                    }
                    if ui.selectable_label(false, d.name(s)).clicked() {
                        new_fit = Some((format!("New {}", d.name(s)), tetherworks_core::dogma::Fit { ship: s, ..Default::default() }));
                    }
                }
                if ships.len() > shown {
                    ui.label(RichText::new(format!("Showing {shown} of {} — type to narrow it down.", ships.len())).color(MUTED));
                }
            }
            None => {}
        }
        if let Some((name, fit)) = new_fit {
            self.add_fit(name, fit);
        }
    }

    // ---------------------------------------------------------------------------------- A fit

    fn fit_view(&mut self, ui: &mut Ui, d: &DogmaData, i: usize) {
        let Facts { role: detected, why, limits, holds } = self.facts(d, i).clone();
        let id = self.fits[i].id;
        let ship = self.fits[i].fit.ship;
        // name, hull, Copy EFT, Delete
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.fits[i].name).font(font_bold(20.0)).desired_width(320.0).hint_text("Fit name"));
            if r.changed() {
                self.changed = true;
            }
            ui.label(RichText::new(format!("{} · {}", d.name(ship), d.group_name(ship))).color(MUTED));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let confirming = self.confirm_delete == Some(id);
                if shaped_button(ui, if confirming { "Delete — sure?" } else { "Delete" }, confirming, 28.0).clicked() {
                    if confirming {
                        self.fits.remove(i);
                        self.facts.remove(&id);
                        self.changed = true;
                        let next = self.fits.first().map(|f| f.id);
                        self.select(next);
                        return;
                    }
                    self.confirm_delete = Some(id);
                }
                let f = &self.fits[i];
                if shaped_button(ui, "Copy EFT", false, 28.0).on_hover_text("Copy this fit to paste into EVE or another tool").clicked() {
                    ui.ctx().copy_text(eft::write(d, &f.name, &f.fit));
                }
            });
        });
        if i >= self.fits.len() || self.fits[i].id != id {
            return; // just deleted
        }
        ui.add_space(10.0);
        // role on the fleet board: detected (with why) or chosen
        ui.horizontal(|ui| {
            ui.label(RichText::new("Role on the fleet board").font(font_bold(13.5)));
            let chosen = self.fits[i].role;
            let shown = chosen.unwrap_or(detected);
            let text = match chosen {
                None => format!("{} (detected)", detected.label()),
                Some(r) => r.label().to_string(),
            };
            egui::ComboBox::from_id_salt(("fleet_role", id)).width(170.0).selected_text(RichText::new(text).color(role_colour(shown))).show_ui(ui, |ui| {
                let mut v = chosen;
                ui.selectable_value(&mut v, None, format!("{} (detected)", detected.label()));
                for r in Role::ALL {
                    ui.selectable_value(&mut v, Some(r), r.label());
                }
                if v != chosen {
                    self.fits[i].role = v;
                    self.changed = true;
                }
            });
            let note = match chosen {
                None => why.clone(),
                Some(r) if r == detected => "Same as detected".into(),
                Some(_) => format!("Detected: {} ({why})", detected.label()),
            };
            ui.label(RichText::new(note).color(MUTED));
        });
        for line in limits {
            ui.label(RichText::new(line).color(ATTENTION));
        }
        if self.fits[i].role.unwrap_or(detected) == Role::Hauler {
            let text: Vec<String> = holds.iter().map(|(l, v)| format!("{l} {} m³", thousands(v.round() as u64))).collect();
            ui.label(RichText::new(format!("Holds (all-V pilot): {}", text.join(" · "))).color(MUTED));
        }
        ui.add_space(14.0);
        for slot in Slot::ALL {
            self.rack(ui, d, i, slot);
        }
        self.drones(ui, d, i);
        ui.add_space(6.0);
        ui.label(RichText::new("Implants").font(font_bold(14.0)).color(GOLD_PALE));
        let note = if self.fits[i].fit.implants.is_empty() {
            "Implants come from the pilot: your characters' synced ones, or the ones set for a hypothetical pilot.".to_string()
        } else {
            let n = self.fits[i].fit.implants.len();
            format!("Implants come from the pilot. The {n} in this fit's text {} kept, but not used.", if n == 1 { "is" } else { "are" })
        };
        ui.label(RichText::new(note).font(font(11.5)).color(MUTED));
        ui.add_space(6.0);
        ui.label(
            RichText::new("Crystals and burst charges are chosen per ship on the fleet board and assumed to be stocked, so cargo isn't needed.")
                .font(font(11.5))
                .color(MUTED),
        );
    }

    /// One rack: its modules (gold tag on the ones the planner counts) and its empty slots.
    fn rack(&mut self, ui: &mut Ui, d: &DogmaData, i: usize, slot: Slot) {
        let ship = self.fits[i].fit.ship;
        let count = d.base(ship, slot.count_attr()).unwrap_or(0.0).max(0.0) as usize;
        let fitted: Vec<usize> =
            (0..self.fits[i].fit.modules.len()).filter(|&m| d.slot(self.fits[i].fit.modules[m].type_id).unwrap_or(Slot::High) == slot).collect();
        if count == 0 && fitted.is_empty() {
            return;
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(slot.label()).font(font_bold(14.0)).color(GOLD_PALE));
            let over = fitted.len() > count;
            ui.label(RichText::new(format!("{} / {count}", fitted.len())).color(if over { ATTENTION } else { MUTED }));
            if over {
                ui.label(RichText::new("more than the hull has").color(ATTENTION));
            }
        });
        ui.add_space(4.0);
        let mut remove = None;
        for &m in &fitted {
            let module = self.fits[i].fit.modules[m].clone();
            let (r, _) = slot_row(ui);
            let p = ui.painter();
            shape(p, r, 6.0, CUT_SMALL, SLOT, Stroke::new(1.0, SLOT_BORDER));
            let mut name = d.name(module.type_id);
            if !module.active {
                name.push_str("  (offline)");
            }
            p.text(
                pos2(r.left() + 12.0, r.center().y),
                Align2::LEFT_CENTER,
                elide(p, &name, font(13.5), r.width() * 0.45),
                font(13.5),
                if module.active { TEXT } else { MUTED },
            );
            // right side, from the right edge in: remove, tag, charge
            let x_r = Rect::from_center_size(pos2(r.right() - 16.0, r.center().y), vec2(22.0, 22.0));
            let x = ui.interact(x_r, ui.scope_id().with(("fleet_rm", i, m)), Sense::click()).on_hover_text("Remove");
            ui.painter().text(x_r.center(), Align2::CENTER_CENTER, "×", font_bold(16.0), if x.hovered() { ATTENTION } else { MUTED });
            if x.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                remove = Some(m);
            }
            let mut right = r.right() - 34.0;
            if let Some(c) = fits::counts(d, module.type_id) {
                right = tag(ui.painter(), pos2(right, r.center().y), c.label());
            }
            if fits::takes_crystals(d, module.type_id) {
                let cr = Rect::from_min_max(pos2(r.left() + r.width() * 0.47, r.top() + 4.0), pos2(right - 8.0, r.bottom() - 4.0));
                let p = ui.painter();
                let text = "Crystal chosen per ship on the fleet board".to_string();
                p.text(pos2(cr.left() + 8.0, cr.center().y), Align2::LEFT_CENTER, elide(p, &text, font(12.5), cr.width() - 16.0), font(12.5), MUTED);
            } else if fits::is_mining_burst(d, module.type_id) {
                let cr = Rect::from_min_max(pos2(r.left() + r.width() * 0.47, r.top() + 4.0), pos2(right - 8.0, r.bottom() - 4.0));
                let p = ui.painter();
                p.text(
                    pos2(cr.left() + 8.0, cr.center().y),
                    Align2::LEFT_CENTER,
                    elide(p, "Charge chosen per ship on the fleet board", font(12.5), cr.width() - 16.0),
                    font(12.5),
                    MUTED,
                );
            }
        }
        for _ in fitted.len()..count {
            let (r, resp) = slot_row(ui);
            let hover = resp.hovered();
            let p = ui.painter();
            shape(p, r, 6.0, CUT_SMALL, if hover { SLOT_LIT } else { GROUND }, Stroke::new(1.0, if hover { GOLD_PALE } else { SLOT_BORDER }));
            p.text(pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, "+ Add a module", font(13.0), if hover { GOLD_PALE } else { MUTED });
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                self.dialog = Dialog::Pick { target: Target::Module(slot), search: String::new(), focus: true };
            }
        }
        if let Some(m) = remove {
            self.fits[i].fit.modules.remove(m);
            self.changed = true;
        }
        ui.add_space(12.0);
    }

    fn drones(&mut self, ui: &mut Ui, d: &DogmaData, i: usize) {
        let counts = eft::drone_counts(&self.fits[i].fit);
        let list = self.counted(ui, d, "Drones", &counts, "+ Add drones", Target::Drone);
        if let Some(list) = list {
            self.fits[i].fit.drones = list.iter().flat_map(|(t, n)| std::iter::repeat_n(*t, *n as usize)).collect();
            self.changed = true;
        }
    }

    /// A list of (item, count) with a count box and remove on each. Returns the list if it changed.
    fn counted(&mut self, ui: &mut Ui, d: &DogmaData, title: &str, items: &[(u32, u32)], add: &str, target: Target) -> Option<Vec<(u32, u32)>> {
        ui.label(RichText::new(title).font(font_bold(14.0)).color(GOLD_PALE));
        ui.add_space(4.0);
        let mut out = items.to_vec();
        let mut changed = false;
        let mut remove = None;
        for (k, (t, n)) in out.iter_mut().enumerate() {
            let (r, _) = slot_row(ui);
            let p = ui.painter();
            shape(p, r, 6.0, CUT_SMALL, SLOT, Stroke::new(1.0, SLOT_BORDER));
            p.text(pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, elide(p, &d.name(*t), font(13.5), r.width() - 230.0), font(13.5), TEXT);
            let mut right = r.right() - 34.0;
            if let Some(c) = fits::counts(d, *t) {
                right = tag(ui.painter(), pos2(right, r.center().y), c.label());
            }
            let nr = Rect::from_min_max(pos2(right - 78.0, r.top() + 4.0), pos2(right - 8.0, r.bottom() - 4.0));
            let mut v = *n;
            if ui.put(nr, egui::DragValue::new(&mut v).range(1..=1_000_000).prefix("× ")).changed() {
                *n = v;
                changed = true;
            }
            let x_r = Rect::from_center_size(pos2(r.right() - 16.0, r.center().y), vec2(22.0, 22.0));
            let x = ui.interact(x_r, ui.scope_id().with(("fleet_rm_item", title, k)), Sense::click()).on_hover_text("Remove");
            ui.painter().text(x_r.center(), Align2::CENTER_CENTER, "×", font_bold(16.0), if x.hovered() { ATTENTION } else { MUTED });
            if x.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                remove = Some(k);
            }
        }
        if let Some(k) = remove {
            out.remove(k);
            changed = true;
        }
        let (r, resp) = slot_row(ui);
        let hover = resp.hovered();
        let p = ui.painter();
        shape(p, r, 6.0, CUT_SMALL, if hover { SLOT_LIT } else { GROUND }, Stroke::new(1.0, if hover { GOLD_PALE } else { SLOT_BORDER }));
        p.text(pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, add, font(13.0), if hover { GOLD_PALE } else { MUTED });
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            self.dialog = Dialog::Pick { target, search: String::new(), focus: true };
        }
        ui.add_space(12.0);
        changed.then_some(out)
    }

    // ------------------------------------------------------------------------------- Item picker

    fn pick_dialog(&mut self, ctx: &egui::Context, d: &DogmaData) {
        let Some(i) = self.sel.and_then(|id| self.fits.iter().position(|f| f.id == id)) else {
            self.dialog = Dialog::None;
            return;
        };
        let Dialog::Pick { target, search, focus } = &mut self.dialog else { return };
        let target = *target;
        let (title, mut items): (String, Vec<u32>) = match target {
            Target::Module(slot) => {
                (format!("Add a module · {}", slot.label()), d.of_category("Module").into_iter().filter(|&t| d.slot(t) == Some(slot)).collect())
            }
            Target::Drone => ("Add drones".into(), d.of_category("Drone")),
        };
        let q = search.trim().to_lowercase();
        items.retain(|&t| q.is_empty() || d.name(t).to_lowercase().contains(&q) || d.group_name(t).to_lowercase().contains(&q));
        items.sort_by_cached_key(|&t| (d.group_name(t).to_string(), d.name(t)));
        let mut picked: Option<Option<u32>> = None;
        let mut close = false;
        let r = egui::Modal::new(egui::Id::unique("fleet_pick")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(RichText::new(title).font(font_bold(16.0)));
            ui.add_space(8.0);
            let te = ui.add(egui::TextEdit::singleline(search).hint_text("Search by name or group").desired_width(f32::INFINITY));
            if *focus {
                te.request_focus();
                *focus = false;
            }
            ui.add_space(6.0);
            egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                let shown = items.len().min(PICK_LIMIT);
                let mut last = "";
                for &t in &items[..shown] {
                    let g = d.group_name(t);
                    if g != last {
                        last = g;
                        ui.add_space(4.0);
                        ui.label(RichText::new(g).font(font_bold(11.5)).color(GOLD_PALE));
                    }
                    ui.horizontal(|ui| {
                        if ui.selectable_label(false, d.name(t)).clicked() {
                            picked = Some(Some(t));
                        }
                        if let Some(c) = fits::counts(d, t) {
                            ui.label(RichText::new(c.label()).font(font_bold(10.5)).color(GOLD));
                        }
                    });
                }
                if items.len() > shown {
                    ui.label(RichText::new(format!("Showing {shown} of {} — type to narrow it down.", items.len())).color(MUTED));
                }
                if items.is_empty() {
                    ui.label(RichText::new("Nothing matches.").color(MUTED));
                }
            });
            ui.add_space(8.0);
            if ui.button("Cancel").clicked() {
                close = true;
            }
        });
        if r.should_close() {
            close = true;
        }
        if let Some(choice) = picked {
            let f = &mut self.fits[i];
            match (target, choice) {
                (Target::Module(_), Some(t)) => f.fit.modules.push(Module::new(t)),
                // a flight of five; the count can be changed afterwards
                (Target::Drone, Some(t)) => f.fit.drones.extend(std::iter::repeat_n(t, 5)),
                _ => {}
            }
            self.changed = true;
            close = true;
        }
        if close {
            self.dialog = Dialog::None;
        }
    }
}

/// Burst and scoop limits for an all-V pilot: "Only 3 Command Burst can run on a Porpoise — 1 not counted".
fn limits(d: &DogmaData, f: &SavedFit) -> Vec<String> {
    if f.fit.modules.is_empty() {
        return vec![];
    }
    let c = Calc::new(d, &f.fit, &d.pilot_all(5), &[]);
    let running = c.running(&f.fit);
    let mut by_group: Vec<(u32, usize, usize)> = vec![];
    for (m, on) in f.fit.modules.iter().zip(&running) {
        if !m.active {
            continue;
        }
        let g = d.types.get(&m.type_id).map_or(0, |t| t.group);
        match by_group.iter_mut().find(|x| x.0 == g) {
            Some(x) => {
                x.1 += 1;
                x.2 += usize::from(*on);
            }
            None => by_group.push((g, 1, usize::from(*on))),
        }
    }
    by_group
        .into_iter()
        .filter(|(_, fitted, run)| run < fitted)
        .map(|(g, fitted, run)| {
            let name = d.groups.get(&g).map_or("of these", String::as_str);
            format!("Only {run} {name} can run on a {} with all-V skills — {} not counted", d.name(f.fit.ship), fitted - run)
        })
        .collect()
}

/// A full-width row for a slot or item.
fn slot_row(ui: &mut Ui) -> (Rect, egui::Response) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width().min(720.0), 34.0), Sense::click());
    ui.add_space(4.0);
    (r, resp)
}

/// A small gold tag ending at `right` (its right edge), centred on `right.y`. Returns its left edge.
fn tag(p: &egui::Painter, right: egui::Pos2, text: &str) -> f32 {
    let g = p.layout_no_wrap(text.to_uppercase(), font_bold(10.0), GOLD);
    let r = Rect::from_min_max(pos2(right.x - g.size().x - 14.0, right.y - 9.0), pos2(right.x, right.y + 9.0));
    p.rect_filled(r, 3.0, SLOT_GOLD);
    p.rect_stroke(r, 3.0, Stroke::new(1.0, GOLD.gamma_multiply(0.6)), egui::StrokeKind::Inside);
    p.galley(pos2(r.left() + 7.0, r.center().y - g.size().y / 2.0), g, GOLD);
    r.left()
}

/// The role as a coloured pill ending at `right`. Chosen roles get a solid outline, detected ones a faint one.
fn role_chip(p: &egui::Painter, right: egui::Pos2, role: Role, chosen: bool) {
    let c = role_colour(role);
    let g = p.layout_no_wrap(role.label().to_string(), font_bold(11.5), c);
    let r = Rect::from_min_max(pos2(right.x - g.size().x - 18.0, right.y - 11.0), pos2(right.x, right.y + 11.0));
    p.rect_filled(r, 11.0, c.gamma_multiply(0.12));
    p.rect_stroke(r, 11.0, Stroke::new(1.0, c.gamma_multiply(if chosen { 0.9 } else { 0.4 })), egui::StrokeKind::Inside);
    p.galley(pos2(r.left() + 9.0, r.center().y - g.size().y / 2.0), g, c);
}

fn no_data(ui: &mut Ui, sh: &mut Shared) {
    ui.add_space(40.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new("Fleet Planner needs updated game data").font(font_bold(16.0)).color(GOLD));
        ui.label(RichText::new("Ships, modules and their mining rules are added to the game data from this version.").color(MUTED));
        ui.add_space(10.0);
        if shaped_button(ui, "Download game data", true, 32.0).clicked() {
            sh.requests.push(Request::BuildGameData);
        }
    });
}

/// The hub tile's best fleet: (m³/h, fleet name), if any.
type BestFleet = Option<(f64, String)>;

impl FleetTool {
    /// The fleet with the most m³/h that your own characters can fully fly: every ship has a fit
    /// and a character pilot (not a hypothetical one) with every skill its hull, modules and charges
    /// need. Cached until fleets, fits, pilots, skills, implants or game data change.
    fn best_fleet(&self, sh: &Shared) -> Option<(f64, String)> {
        let d = sh.dogma.clone();
        if d.is_empty() {
            return None;
        }
        let keys: Vec<String> = self.fleets.iter().map(|f| self.fleet_key(sh, f)).collect();
        let key = format!("{}|{}", Arc::as_ptr(&d) as usize, keys.join(";"));
        let mut cache = self.best.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((k, v)) = cache.as_ref()
            && *k == key
        {
            return v.clone();
        }
        let pilot = board::pilots(&d, sh, &self.hypos);
        let mut best: Option<(f64, String)> = None;
        for f in &self.fleets {
            if f.ships.is_empty() || !f.ships.iter().all(|s| matches!(s.pilot, PilotRef::Character(_))) {
                continue;
            }
            let r = fleets::work(&d, f, &self.fits, &pilot, None);
            let flyable = r.ships.len() == f.ships.len()
                && f.ships.iter().zip(&r.ships).all(|(s, sr)| match (pilot(s.pilot), &sr.fit) {
                    (Some(p), Some(fit)) => fleets::missing_skills(&d, fit, &p).is_empty(),
                    _ => false,
                });
            if flyable && r.m3h > 0.0 && best.as_ref().is_none_or(|(m, _)| r.m3h > *m) {
                best = Some((r.m3h, f.name.clone()));
            }
        }
        *cache = Some((key, best.clone()));
        best
    }
}

impl Tool for FleetTool {
    fn id(&self) -> &'static str {
        "fleet"
    }

    fn name(&self) -> &'static str {
        "Fleet Planner"
    }

    fn tagline(&self) -> &'static str {
        "Mining fleet output from fits, skills and pilots"
    }

    fn icon(&self) -> Icon {
        Icon::Mining
    }

    fn tick(&mut self, _sh: &mut Shared) {}

    fn ui(&mut self, ui: &mut Ui, sh: &mut Shared) {
        let d: Arc<DogmaData> = sh.dogma.clone();
        egui::CentralPanel::default_margins()
            .frame(egui::Frame::new().fill(GROUND).inner_margin(egui::Margin { left: 16, right: 16, top: 6, bottom: 8 }))
            .show(ui, |ui| {
                sh.update_banner(ui);
                self.header(ui, sh);
                // game data from before this version has no racks or group names: ask for an update
                if d.is_empty() || d.groups.is_empty() {
                    no_data(ui, sh);
                    return;
                }
                self.tabs(ui);
                match self.tab {
                    Tab::Fits => self.fits_tab(ui, &d),
                    Tab::Fleets => self.fleets_tab(ui, sh, &d),
                    Tab::Clear => self.site_tab(ui, sh, &d),
                }
            });
        if self.changed {
            self.changed = false;
            self.settle_fits(&d);
            self.facts.clear();
            self.fits_gen += 1;
            self.save_fits();
        }
        if self.fleets_changed {
            self.fleets_changed = false;
            self.save_fleets();
        }
        if self.hypos_changed {
            self.hypos_changed = false;
            self.hypos_gen += 1;
            self.save_hypos();
        }
        if self.site_changed {
            self.site_changed = false;
            self.save_site();
        }
    }

    fn menu(&mut self, ui: &mut Ui, sh: &mut Shared) {
        if ui.add_enabled(!sh.dogma.is_empty(), egui::Button::new("Add a fit…")).clicked() {
            self.tab = Tab::Fits;
            self.add = Some(Add::Paste { text: String::new() });
            self.settings_dirty = true;
            ui.close();
        }
    }

    fn summary(&self, sh: &Shared) -> Summary {
        let n = self.fits.len();
        let f = self.fleets.len();
        let mut s = Summary {
            dial: None,
            lines: vec![
                vec![(f.to_string(), Tone::Bold), (if f == 1 { " fleet".into() } else { " fleets".into() }, Tone::Muted)],
                vec![(n.to_string(), Tone::Bold), (if n == 1 { " fit".into() } else { " fits".into() }, Tone::Muted)],
            ],
            feature: None,
        };
        if let Some((m3h, name)) = self.best_fleet(sh) {
            let value = thousands(m3h.round() as u64);
            s.lines.insert(0, vec![("Best ".into(), Tone::Muted), (value.clone(), Tone::Pale), (" m\u{b3}/h \u{b7} ".into(), Tone::Muted), (name.clone(), Tone::Bold)]);
            s.feature = Some(Feature::Figure { value, unit: "m\u{b3}/h".into(), label: name });
        }
        s
    }

    fn modal_open(&self) -> bool {
        !matches!(self.dialog, Dialog::None)
    }

    fn store_settings(&self, s: &mut Settings) {
        s.set("fleet_tab", self.tab.key());
        s.set("fleet_working", self.work_open);
        if let Some(id) = self.fleet_sel {
            s.set("fleet_fleet", id);
        }
        if let Some(id) = self.sel {
            s.set("fleet_fit", id);
        }
    }

    fn settings_changed(&mut self) -> bool {
        std::mem::take(&mut self.settings_dirty)
    }

    fn save(&mut self) {
        self.save_fits();
        self.save_fleets();
        self.save_site();
    }

    fn dialogs(&mut self, ctx: &egui::Context, sh: &mut Shared) {
        if matches!(self.dialog, Dialog::Pick { .. }) {
            let d = sh.dogma.clone();
            self.pick_dialog(ctx, &d);
            if self.modal_open() {
                return;
            }
            if self.changed {
                self.changed = false;
                self.settle_fits(&d);
                self.facts.clear();
                self.fits_gen += 1;
                self.save_fits();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eft::tests::*;

    #[test]
    fn tabs_round_trip() {
        for t in Tab::ALL {
            assert_eq!(Tab::from_key(t.key()), Some(t));
        }
        assert_eq!(Tab::from_key("pilots"), None);
    }

    /// Runs the tool for real, headless: placing a pilot by clicking the board used to crash (the
    /// card and edge arrows read last frame's numbers, one ship short).
    #[test]
    fn placing_a_pilot_on_the_board() {
        if cfg!(target_os = "macos") {
            return; // the data folder there follows HOME, which other tests share
        }
        let dir = std::env::temp_dir().join(format!("tw-fleet-board-{}", std::process::id()));
        let folder = dir.join("Tetherworks");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/dogma_fixture.json"), folder.join("dogma.json")).unwrap();
        // SAFETY: no other test in this crate reads these
        unsafe {
            std::env::set_var("XDG_DATA_HOME", &dir);
            std::env::set_var("APPDATA", &dir);
        }
        let ctx = egui::Context::default();
        tetherworks_core::theme::install(&ctx);
        let mut sh = Shared::new(ctx.clone());
        assert!(!sh.dogma.is_empty(), "the fixture loaded as game data");
        let mut tool = FleetTool::new(&sh);
        let d = data();
        let r = eft::read(&d, PORPOISE).unwrap();
        tool.fits.push(SavedFit { id: 1, name: r.name, fit: r.fit, role: None });
        tool.tab = Tab::Fleets;
        tool.new_fleet();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
        let at = egui::pos2(700.0, 600.0);
        let frame = |events: Vec<egui::Event>, tool: &mut FleetTool, sh: &mut Shared| {
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| tool.ui(ui, sh));
            out.textures_delta.clear(); // headless: nothing applies the font atlas
        };
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(vec![], &mut tool, &mut sh);
        frame(vec![egui::Event::PointerMoved(at)], &mut tool, &mut sh);
        for n in 0..3 {
            tool.pick = Some(PilotRef::Hypo(tool.hypos[0].id));
            frame(vec![button(true)], &mut tool, &mut sh);
            frame(vec![button(false)], &mut tool, &mut sh);
            frame(vec![], &mut tool, &mut sh);
            assert_eq!(tool.fleets[0].ships.len(), n + 1, "placed by clicking the board");
            assert_eq!(tool.ship_sel, tool.fleets[0].ships.last().map(|s| s.id), "its card opens");
        }
        // give one a fit and work it out
        tool.fleets[0].ships[0].fit = Some(1);
        tool.fleets_changed = true;
        frame(vec![], &mut tool, &mut sh);
        // the other tabs draw too: Clear a site with a scan, and the Fits screen
        tool.site.text = "Omber\t10,114\t6,068 m3\t1,110,000.00 ISK\t25 km\nJaspet\t1,192\t2,384 m3\t379,000.00 ISK\t26 km\nNope\t1\t1 m3\t1 ISK\t1 km".into();
        tool.site.fleet = Some(tool.fleets[0].id);
        tool.tab = Tab::Clear;
        frame(vec![], &mut tool, &mut sh);
        let (scan, res) = tool.site_result(&sh.dogma.clone(), &sh, tool.fleets[0].id).unwrap();
        assert_eq!((scan.rocks.len(), scan.unknown.len()), (2, 1));
        assert_eq!(res.ores.len(), 2);
        tool.tab = Tab::Fits;
        tool.sel = Some(1);
        frame(vec![], &mut tool, &mut sh);
        // the hub's best fleet: hypothetical pilots don't count
        assert_eq!(tool.best_fleet(&sh), None);
        let gd = sh.dogma.clone();
        let mine = |level: u8| {
            let mut skills = HashMap::new();
            let levels = gd.pilot_all(level).skills.into_iter().collect();
            skills.insert(7u64, tetherworks_core::esi::CharSkills { levels, total_sp: 0 });
            Arc::new(skills)
        };
        for s in tool.fleets[0].ships.iter_mut() {
            s.pilot = PilotRef::Character(7);
            s.fit = Some(1);
        }
        assert_eq!(tool.best_fleet(&sh), None, "a character whose skills aren't synced");
        sh.skills = mine(5);
        let (m3h, name) = tool.best_fleet(&sh).expect("my own character, every skill at V");
        assert!(m3h > 0.0);
        assert_eq!(name, tool.fleets[0].name);
        sh.skills = mine(0);
        assert_eq!(tool.best_fleet(&sh), None, "can't fly the Porpoise");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn burst_limits_are_flagged() {
        let d = data();
        let r = eft::read(&d, PORPOISE).unwrap();
        let mut f = SavedFit { id: 1, name: r.name, fit: r.fit, role: None };
        assert!(limits(&d, &f).is_empty(), "2 bursts on a Porpoise with a Command Processor rig all run");
        let burst = d.type_by_name("Mining Foreman Burst II").unwrap();
        f.fit.modules.push(Module::new(burst));
        f.fit.modules.push(Module::new(burst));
        let l = limits(&d, &f);
        assert_eq!(l.len(), 1, "{l:?}");
        assert!(l[0].starts_with("Only 3 Command Burst can run on a Porpoise"), "{}", l[0]);
        assert!(l[0].ends_with("1 not counted"), "{}", l[0]);
    }
}
