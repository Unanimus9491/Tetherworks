//! Planetary Interaction, in three tabs: **Plans** (PI chains planned per character, drawn upright
//! like the Industry Planner's worktree, checked against that character's skills), **Colonies**
//! (every character's real colonies from EVE, leading with how many facilities are active) and
//! **Totals** (what all the plans make).
//!
//! Design rule (agreed with Unan): spacious and good-looking, not info-dense. Cards show only the
//! item, how many per hour and how many facilities; the sums live one click away.

use eframe::egui::{self, Align, Align2, Color32, CursorIcon, Layout, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, Ui, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use tetherworks_core::colonies::{self, Colony, short_left};
use tetherworks_core::gamedata::atomic_write;
use tetherworks_core::icons::Icons;
use tetherworks_core::map;
use tetherworks_core::motifs::{MOTIF_R, Motif, paint_motif_at, paint_sweep};
use tetherworks_core::pi::{self, ChainNode, PiData};
use tetherworks_core::settings::Settings;
use tetherworks_core::shared::{Request, Shared, SkillSource, skills_from};
use tetherworks_core::theme::*;
use tetherworks_core::tool::{Icon, Summary, Tone, Tool};
use tetherworks_core::widgets::*;

const PLANS_FILE: &str = "pi_plans.json";
/// "Plan with PI" from the Industry Planner prefills a rate that makes the quantity in this many days.
const PLAN_WITH_PI_DAYS: f64 = 7.0;
/// Card and band geometry, in canvas units (zoom 1).
const CARD: Vec2 = vec2(212.0, 118.0);
const BAND: f32 = 176.0;
const COL: f32 = 250.0;
const LEFT: f32 = 130.0;
const CUT: f32 = 10.0;

/// One PI plan: make `rate` of `product` per hour.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub id: u64,
    pub product: u32,
    pub rate: u32,
    /// Shown instead of the product's name when set.
    #[serde(default)]
    pub name: String,
}

/// Plans by character ID.
type Plans = BTreeMap<u64, Vec<Plan>>;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Sel {
    Character(u64),
}

/// Colonies tab: one character's colonies, each read against the game data (login order, account, colonies).
type Group<'a> = (usize, &'a tetherworks_core::esi::Account, Vec<(&'a Colony, colonies::Status)>);

/// The tool's tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Plans,
    Colonies,
    Totals,
    Locations,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::Plans, Tab::Colonies, Tab::Totals, Tab::Locations];
    fn key(self) -> &'static str {
        match self {
            Tab::Plans => "plans",
            Tab::Colonies => "colonies",
            Tab::Totals => "totals",
            Tab::Locations => "locations",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Tab::Plans => "Plans",
            Tab::Colonies => "Colonies",
            Tab::Totals => "Totals",
            Tab::Locations => "Locations",
        }
    }
    fn from_key(k: &str) -> Option<Tab> {
        Tab::ALL.into_iter().find(|t| t.key() == k)
    }
}

/// Skill levels used by the skill check: from a character, or set by hand for planning.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Skills {
    source: SkillSource,
    ccu: u8,
    ic: u8,
    /// Levels changed by hand while showing a character's skills ("planning ahead").
    overridden: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    pan: Vec2,
    zoom: f32,
    fit: bool,
}

enum Dialog {
    None,
    /// Pick a product for a new plan (or a changed product when `change` is set).
    Product { search: String, change: Option<u64>, focus: bool },
    Rename { id: u64, name: String, focus: bool },
    /// From the Industry Planner: plan making `qty` of `product` for a character.
    PlanWithPi { product: u32, qty: u64, character: Option<u64>, rate: u32 },
    Delete { id: u64 },
}

pub struct PiTool {
    dir: PathBuf,
    icons: Icons,
    plans: Plans,
    next_id: u64,
    sel: Option<Sel>,
    tab: Tab,
    /// Colonies tab: only colonies that need attention.
    attention_only: bool,
    /// Colonies tab: the card opened to list its facilities.
    open_colony: Option<u64>,
    /// Locations tab: the system shown, the search, the highlighted suggestion, which security
    /// bands the search shows (high, low, null, wormhole), the plan lit up, and pinned systems.
    loc_system: Option<u32>,
    loc_query: String,
    loc_hi: usize,
    loc_bands: [bool; 4],
    loc_plan: Option<u64>,
    pinned: Vec<u32>,
    /// The tool that sent us here ("‹ Back to Industry Planner").
    back_to: Option<&'static str>,
    plan: Option<u64>,
    view: View,
    drawer: bool,
    skills: Skills,
    heads: u32,
    link_margin: u32,
    dialog: Dialog,
    settings_dirty: bool,
}

/// Colours for characters (chips, Totals bars), in login order.
const CHAR_COLOURS: [Color32; 6] = [
    GOLD,
    Color32::from_rgb(0x7f, 0xb2, 0xe5),
    Color32::from_rgb(0x9c, 0xc9, 0x8a),
    Color32::from_rgb(0xe0, 0x6f, 0xb0),
    Color32::from_rgb(0x9a, 0x83, 0xd6),
    Color32::from_rgb(0xe8, 0x74, 0x3b),
];
/// Green for success (running, fits) and terracotta for attention: Unan's colour schema, in core::theme.
const OK: Color32 = SUCCESS;

/// Soft colours for planet types (dots on raw material cards and the legend).
fn planet_colour(t: &str) -> Color32 {
    match t {
        "Barren" => Color32::from_rgb(0xa8, 0x9f, 0x94),
        "Gas" => Color32::from_rgb(0xe6, 0xc3, 0x5c),
        "Ice" => Color32::from_rgb(0xbf, 0xe3, 0xf2),
        "Lava" => Color32::from_rgb(0xe8, 0x74, 0x3b),
        "Oceanic" => Color32::from_rgb(0x3f, 0x8f, 0xd8),
        "Plasma" => Color32::from_rgb(0xe0, 0x6f, 0xb0),
        "Storm" => Color32::from_rgb(0x9a, 0x83, 0xd6),
        "Temperate" => Color32::from_rgb(0x7c, 0xc5, 0x76),
        _ => MUTED,
    }
}

fn tier_name(t: u8) -> &'static str {
    match t {
        0 => "Raw",
        1 => "Processed",
        2 => "Refined",
        3 => "Specialized",
        _ => "Advanced",
    }
}

fn tier_colour(t: u8) -> Color32 {
    match t {
        0 => Color32::from_rgb(0x6f, 0x67, 0x5f),
        1 => GOLD_PALE,
        2 => Color32::from_rgb(0xff, 0xc5, 0x4d),
        _ => GOLD,
    }
}

/// What a plan needs: its chain, planets and fit, worked out from the game data.
struct Worked {
    chain: Vec<ChainNode>,
    planets: Vec<pi::PlanetPlan>,
    fits: Vec<pi::Fit>,
}

fn work(pi: &PiData, plan: &Plan, ccu: u8, heads: u32, margin: f64) -> Worked {
    let chain = pi::chain(pi, plan.product, plan.rate as f64);
    let planets = pi::planets(pi, &chain, heads, ccu, margin);
    let fits = planets.iter().map(|p| pi::fit(pi, p, ccu, margin)).collect();
    Worked { chain, planets, fits }
}

impl PiTool {
    pub fn new(sh: &Shared) -> Self {
        let dir = sh.dir.clone();
        // plans are the user's work: an unreadable file is set aside, never overwritten
        let plans: Plans = tetherworks_core::gamedata::load_or_set_aside(&dir.join(PLANS_FILE)).unwrap_or_default();
        let next_id = plans.values().flatten().map(|p| p.id).max().unwrap_or(0) + 1;
        let mut tool = Self {
            icons: Icons::new(dir.join("icons"), sh.ctx.clone()),
            dir,
            plans,
            next_id,
            sel: None,
            tab: sh.settings.get::<String>("pi_tab").as_deref().and_then(Tab::from_key).unwrap_or(Tab::Plans),
            attention_only: false,
            open_colony: None,
            loc_system: sh.settings.get("pi_location"),
            loc_query: String::new(),
            loc_hi: 0,
            loc_bands: [true; 4],
            loc_plan: None,
            pinned: sh.settings.get("pi_pinned_systems").unwrap_or_default(),
            back_to: None,
            plan: None,
            view: View { pan: Vec2::ZERO, zoom: 1.0, fit: true },
            drawer: false,
            skills: Skills { source: SkillSource::Manual, ccu: 4, ic: 4, overridden: false },
            heads: sh.settings.get("pi_heads").unwrap_or(6),
            link_margin: sh.settings.get("pi_link_margin").unwrap_or(10),
            dialog: Dialog::None,
            settings_dirty: false,
        };
        let last: Option<u64> = sh.settings.get("pi_character");
        tool.select(last.filter(|id| sh.accounts.iter().any(|a| a.character_id == *id)).map(Sel::Character), sh);
        // automated screenshots: BPO_TEST_PI=totals | colonies | drawer
        if sh.test {
            match std::env::var("BPO_TEST_PI").as_deref() {
                Ok("totals") => tool.tab = Tab::Totals,
                Ok("colonies") => tool.tab = Tab::Colonies,
                Ok("planwithpi") => {
                    tool.dialog = Dialog::PlanWithPi { product: 9848, qty: 100, character: sh.accounts.first().map(|a| a.character_id), rate: 1 };
                    tool.back_to = Some("industry");
                }
                Ok("locations") => {
                    tool.tab = Tab::Locations;
                    tool.loc_plan = tool.plans.values().flatten().next().map(|p| p.id);
                }
                Ok("locations-search") => {
                    tool.tab = Tab::Locations;
                    tool.loc_query = std::env::var("BPO_TEST_LOCQ").unwrap_or_else(|_| "a".into());
                }
                Ok("colonies-attention") => {
                    tool.tab = Tab::Colonies;
                    tool.attention_only = true;
                    tool.open_colony = sh.colonies.values().flatten().map(|c| c.planet_id).min();
                }
                Ok("drawer") => tool.drawer = true,
                _ => {}
            }
        }
        tool
    }

    fn save_plans(&self) {
        if let Ok(json) = serde_json::to_vec_pretty(&self.plans) {
            let _ = atomic_write(&self.dir.join(PLANS_FILE), &json);
        }
    }

    /// The character's skill levels, or None if they haven't synced.
    fn char_levels(sh: &Shared, id: u64) -> Option<(u8, u8)> {
        Some((sh.skill_level(id, pi::SKILL_COMMAND_CENTER)?, sh.skill_level(id, pi::SKILL_PLANETS)?))
    }

    /// Select a character and reset the view and skill check to match.
    fn select(&mut self, sel: Option<Sel>, sh: &Shared) {
        self.sel = sel;
        self.plan = match sel {
            Some(Sel::Character(id)) => self.plans.get(&id).and_then(|v| v.first()).map(|p| p.id),
            _ => None,
        };
        self.view.fit = true;
        self.reset_skills(sh);
        if let Some(Sel::Character(id)) = sel {
            self.settings_dirty = true;
            let _ = id;
        }
    }

    fn reset_skills(&mut self, sh: &Shared) {
        if let Some(Sel::Character(id)) = self.sel
            && let Some((ccu, ic)) = Self::char_levels(sh, id)
        {
            self.skills = Skills { source: SkillSource::Character(id), ccu, ic, overridden: false };
        } else {
            self.skills.source = SkillSource::Manual;
            self.skills.overridden = false;
        }
    }

    fn char_plans(&self, id: u64) -> &[Plan] {
        self.plans.get(&id).map_or(&[], |v| v.as_slice())
    }

    /// Planets a character's plans use, and how many they may run (None if skills unknown).
    fn char_planets(&self, sh: &Shared, id: u64) -> (u32, Option<u32>) {
        let levels = Self::char_levels(sh, id);
        let ccu = levels.map_or(5, |l| l.0);
        let layouts: Vec<Vec<pi::PlanetPlan>> = self.char_plans(id).iter().map(|p| work(&sh.pi, p, ccu, self.heads, self.margin()).planets).collect();
        let used = pi::combined_planets(&sh.pi, &layouts, ccu, self.margin()).len() as u32;
        (used, levels.map(|l| pi::planet_cap(l.1)))
    }

    fn margin(&self) -> f64 {
        self.link_margin as f64 / 100.0
    }

    fn plan_name(&self, pi: &PiData, p: &Plan) -> String {
        if p.name.trim().is_empty() { pi.name(p.product).to_string() } else { p.name.clone() }
    }

    // ------------------------------------------------------------------ top: header, characters
    fn header(&mut self, ui: &mut Ui, sh: &mut Shared) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if let Some(from) = self.back_to {
                let label = if from == "industry" { "‹ Back to Industry Planner" } else { "‹ Back" };
                if shaped_button(ui, label, false, 30.0).clicked() {
                    self.back_to = None;
                    sh.requests.push(Request::OpenTool(from));
                }
                ui.add_space(6.0);
            }
            if home_button(ui).on_hover_text("Back to the hub (Ctrl+H)").clicked() {
                self.back_to = None;
                sh.requests.push(Request::Home);
            }
            ui.label(RichText::new("›").font(font_bold(22.0)).color(MUTED));
            ui.label(RichText::new("Planetary Interaction").font(font_bold(26.0)));
        });
        ui.add_space(4.0);
    }

    /// Plans · Colonies · Totals, with a gold underline on the open tab.
    fn tabs(&mut self, ui: &mut Ui, sh: &Shared) {
        let plans: usize = self.plans.values().map(Vec::len).sum();
        let cols: usize = sh.colonies.values().map(Vec::len).sum();
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
        ui.painter().line_segment([row.left_bottom(), row.right_bottom()], Stroke::new(1.0, BORDER));
        let mut x = row.left();
        for t in Tab::ALL {
            let count = match t {
                Tab::Plans => Some(plans),
                Tab::Colonies => Some(cols),
                Tab::Totals | Tab::Locations => None,
            };
            let name = ui.painter().layout_no_wrap(t.label().to_string(), font_bold(14.5), TEXT);
            let n = count.map(|c| ui.painter().layout_no_wrap(c.to_string(), font(12.5), MUTED));
            let w = 32.0 + name.size().x + n.as_ref().map_or(0.0, |n| n.size().x + 7.0);
            let r = Rect::from_min_max(pos2(x, row.top()), pos2(x + w, row.bottom()));
            let resp = ui.interact(r, ui.scope_id().with(("pi_tab", t.key())), Sense::click());
            let on = self.tab == t;
            let c = if on || resp.hovered() { TEXT } else { MUTED };
            let ny = r.center().y - name.size().y / 2.0;
            let nw = name.size().x;
            ui.painter().galley(pos2(r.left() + 16.0, ny), name, c);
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

    fn characters(&mut self, ui: &mut Ui, sh: &mut Shared) {
        let mut pick = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
            for (i, a) in sh.accounts.iter().enumerate() {
                let (used, cap) = self.char_planets(sh, a.character_id);
                let sub = match cap {
                    Some(c) => format!("{used} of {c} planets"),
                    None => format!("{used} planets · log in again for skills"),
                };
                let over = cap.is_some_and(|c| used > c);
                let on = self.sel == Some(Sel::Character(a.character_id));
                let portrait = if sh.test { None } else { self.icons.portrait(a.character_id).cloned() };
                if chip(ui, portrait.as_ref(), CHAR_COLOURS[i % CHAR_COLOURS.len()], &a.name, &sub, over, on).clicked() {
                    pick = Some(Sel::Character(a.character_id));
                }
            }
        });
        if let Some(p) = pick
            && self.sel != Some(p)
        {
            self.select(Some(p), sh);
        }
        ui.add_space(12.0);
    }

    fn plan_cards(&mut self, ui: &mut Ui, sh: &mut Shared, id: u64) {
        let ccu = Self::char_levels(sh, id).map_or(5, |l| l.0);
        let mut open = None;
        let mut menu: Option<(u64, bool)> = None; // (plan, delete?)
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
            for p in self.char_plans(id) {
                let w = work(&sh.pi, p, ccu, self.heads, self.margin());
                let ok = w.fits.iter().all(|f| f.fits());
                let made = w.chain.first().map_or(0.0, |n| n.per_hour);
                let sub = format!("{} / hour · {} planet{}", thousands(made.round() as u64), w.planets.len(), if w.planets.len() == 1 { "" } else { "s" });
                let resp = plan_card(ui, &self.plan_name(&sh.pi, p), &sub, ok, self.plan == Some(p.id));
                if resp.clicked() {
                    open = Some(p.id);
                }
                resp.context_menu(|ui| {
                    if ui.button("Rename…").clicked() {
                        menu = Some((p.id, false));
                        ui.close();
                    }
                    if ui.button(RichText::new("Delete").color(MISSING_WARN)).clicked() {
                        menu = Some((p.id, true));
                        ui.close();
                    }
                });
            }
            if add_card(ui).on_hover_text("Plan a new PI chain for this character").clicked() {
                self.dialog = Dialog::Product { search: String::new(), change: None, focus: true };
            }
        });
        if let Some(p) = open {
            self.plan = Some(p);
            self.view.fit = true;
        }
        match menu {
            Some((p, false)) => {
                let name = self.char_plans(id).iter().find(|x| x.id == p).map(|x| x.name.clone()).unwrap_or_default();
                self.dialog = Dialog::Rename { id: p, name, focus: true };
            }
            Some((p, true)) => self.dialog = Dialog::Delete { id: p },
            None => {}
        }
        ui.add_space(12.0);
    }

    // ------------------------------------------------------------------ toolbar
    fn toolbar(&mut self, ui: &mut Ui, sh: &mut Shared, id: u64, w: &Worked) {
        let ok = verdict(w, self.skills.ic, self.all_planets(sh, id, w)).0;
        let tot = pi::factory_totals(&w.chain);
        let raws = pi::raw_needs(&w.chain).len();
        let drawer_open = self.drawer;
        let mut toggle = false;
        let current = self.plan;
        let Some(plan) = self.plans.get_mut(&id).and_then(|v| v.iter_mut().find(|p| Some(p.id) == current)) else { return };
        let mut change_product = false;
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.label(RichText::new("Make").color(MUTED));
            if shaped_button(ui, &format!("{}  ›", sh.pi.name(plan.product)), false, 30.0).on_hover_text("Choose another product").clicked() {
                change_product = true;
            }
            let mut rate = plan.rate as i32;
            ui.add(egui::DragValue::new(&mut rate).range(1..=500).speed(0.2));
            if rate as u32 != plan.rate {
                plan.rate = rate.max(1) as u32;
                changed = true;
            }
            ui.label(RichText::new("per hour").color(MUTED));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(4.0);
                let label = if ok { "Skill check · fits" } else { "Skill check · doesn't fit" };
                if pill(ui, label, if ok { OK } else { MISSING_WARN }, drawer_open).clicked() {
                    toggle = true;
                }
                ui.add_space(16.0);
                // right to left: raw materials last on screen
                stat(ui, raws as u64, "raw materials");
                for (f, n) in tot.values().rev() {
                    stat(ui, *n as u64, f.label());
                }
            });
        });
        let plan_id = plan.id;
        if toggle {
            self.drawer = !self.drawer;
        }
        if change_product {
            self.dialog = Dialog::Product { search: String::new(), change: Some(plan_id), focus: true };
        }
        if changed {
            self.save_plans();
        }
        ui.add_space(10.0);
    }

    /// Planets the selected character's other plans use.
    /// Planets this character needs for all their plans together, the open one as `w` shows it:
    /// plans share a factory planet, or an extraction planet for the same raws, where it fits.
    fn all_planets(&self, sh: &Shared, id: u64, w: &Worked) -> u32 {
        let mut layouts: Vec<Vec<pi::PlanetPlan>> = vec![w.planets.clone()];
        layouts.extend(self.char_plans(id).iter().filter(|p| Some(p.id) != self.plan).map(|p| work(&sh.pi, p, self.skills.ccu, self.heads, self.margin()).planets));
        pi::combined_planets(&sh.pi, &layouts, self.skills.ccu, self.margin()).len() as u32
    }

    // ------------------------------------------------------------------ canvas
    fn canvas(&mut self, ui: &mut Ui, pi: &PiData, w: &Worked, act: &HashMap<u32, colonies::ItemActivity>, test: bool) {
        let nodes = &w.chain;
        let legend_h = 34.0;
        let rect = ui.available_rect_before_wrap();
        let rect = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.max.y - legend_h));
        let bg = ui.allocate_rect(rect, Sense::click_and_drag());
        let top = nodes.first().map_or(0, |n| n.tier);
        let leaves = nodes.iter().filter(|n| n.kids.is_empty()).count().max(1);
        let world = vec2(LEFT + leaves as f32 * COL + 30.0, (top as f32 + 1.0) * BAND);
        let view = &mut self.view;
        if view.fit {
            view.fit = false;
            let z = ((rect.width() - 20.0) / world.x).min((rect.height() - 10.0) / world.y).clamp(0.35, 1.0);
            view.zoom = z;
            view.pan = vec2(((rect.width() - world.x * z) / 2.0).max(0.0), ((rect.height() - world.y * z) / 2.0).max(0.0));
        }
        if bg.dragged() {
            view.pan += bg.drag_delta();
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        if bg.hovered() {
            let (scroll, pinch, pointer) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta(), i.pointer.hover_pos()));
            let factor = pinch * (scroll * 0.0025).exp();
            if (factor - 1.0).abs() > 1e-4
                && let Some(p) = pointer
            {
                let z = (view.zoom * factor).clamp(0.3, 1.6);
                let at = p - rect.min;
                view.pan = at - (at - view.pan) * (z / view.zoom);
                view.zoom = z;
            }
        }
        let z = view.zoom;
        let to_screen = |p: Pos2| rect.min + view.pan + p.to_vec2() * z;
        let painter = ui.painter_at(rect);

        // dot-grid sheet
        let step = 22.0 * z;
        if step > 6.0 {
            let off = vec2(view.pan.x.rem_euclid(step), view.pan.y.rem_euclid(step));
            let mut y = rect.top() + off.y;
            while y < rect.bottom() {
                let mut x = rect.left() + off.x;
                while x < rect.right() {
                    painter.circle_filled(pos2(x, y), 0.8, Color32::from_white_alpha(10));
                    x += step;
                }
                y += step;
            }
        }
        // thin rules between tiers, quiet labels on the left
        for i in 0..=top {
            let tier = top - i;
            let y0 = to_screen(pos2(0.0, i as f32 * BAND)).y;
            if i > 0 {
                painter.line_segment([pos2(rect.left() + 18.0, y0), pos2(rect.right() - 18.0, y0)], Stroke::new(1.0, BORDER));
            }
            let ly = y0 + BAND * z / 2.0;
            painter.text(pos2(rect.left() + 22.0, ly - 9.0), Align2::LEFT_CENTER, format!("P{tier}"), font_bold(15.0), GOLD_PALE);
            painter.text(pos2(rect.left() + 22.0, ly + 9.0), Align2::LEFT_CENTER, tier_name(tier), font(12.0), MUTED);
        }

        // card positions, hover and the lit branch
        let card_at = |n: &ChainNode| {
            let x = LEFT + COL * (n.x + 0.5) - CARD.x / 2.0;
            let y = (top - n.tier) as f32 * BAND + (BAND - CARD.y) / 2.0;
            Rect::from_min_size(to_screen(pos2(x, y)), CARD * z)
        };
        let rects: Vec<Rect> = nodes.iter().map(card_at).collect();
        let pointer = ui.input(|i| i.pointer.hover_pos()).filter(|p| rect.contains(*p) && !bg.dragged());
        let hover = pointer.and_then(|p| rects.iter().position(|r| r.contains(p)));
        let mut lit: HashSet<usize> = HashSet::new();
        if let Some(h) = hover {
            let mut i = Some(h);
            while let Some(j) = i {
                lit.insert(j);
                i = nodes[j].parent;
            }
            let mut stack = vec![h];
            while let Some(j) = stack.pop() {
                lit.insert(j);
                stack.extend(&nodes[j].kids);
            }
        }
        let dim = |i: usize| hover.is_some() && !lit.contains(&i);

        // links: dashed gold curves from each input up to the card it feeds, ending in a dot
        for (i, n) in nodes.iter().enumerate() {
            let Some(p) = n.parent else { continue };
            let (a, b) = (rects[i].center_top(), rects[p].center_bottom() + vec2(0.0, 4.0 * z));
            let my = (a.y + b.y) / 2.0;
            let pts: Vec<Pos2> = (0..=24)
                .map(|k| {
                    let t = k as f32 / 24.0;
                    let u = 1.0 - t;
                    let x = u * u * u * a.x + 3.0 * u * u * t * a.x + 3.0 * u * t * t * b.x + t * t * t * b.x;
                    let y = u * u * u * a.y + 3.0 * u * u * t * my + 3.0 * u * t * t * my + t * t * t * b.y;
                    pos2(x, y)
                })
                .collect();
            let alpha = if dim(i) || dim(p) { 0.16 } else { 0.55 };
            painter.extend(egui::Shape::dashed_line(&pts, Stroke::new(2.0 * z.max(0.5), GOLD.gamma_multiply(alpha)), 6.0 * z, 5.0 * z));
            painter.circle_filled(b - vec2(0.0, 1.0 * z), 4.0 * z, GOLD.gamma_multiply(alpha + 0.2));
        }
        // cards: alive where this character's colonies are making them
        let moving = animations() && !test;
        let t = if moving { ui.input(|i| i.time) as f32 } else { 0.0 };
        for (i, n) in nodes.iter().enumerate() {
            self.card(&painter, rects[i], z, pi, n, i == 0, hover.is_some() && lit.contains(&i), dim(i), act.get(&n.item), t, moving);
        }
        if hover.is_some() || (moving && nodes.iter().any(|n| act.get(&n.item).is_some_and(|a| a.running()))) {
            ui.ctx().request_repaint();
        }
        // hover: where each stage is running (or idle)
        if let Some(h) = hover
            && !bg.dragged()
        {
            let n = &nodes[h];
            let places = act.get(&n.item).map(|a| a.places.clone()).unwrap_or_default();
            let name = pi.name(n.item).to_string();
            // more running than planned: what they really make against the plan
            let over = act.get(&n.item).filter(|a| n.factory.is_some() && a.active > n.factories).zip(pi.recipe(n.item)).map(|(a, s)| {
                format!("Running: {} factories ≈ {}/hour (plan {}/hour)", a.active, thousands((a.active as f64 * s.out_per_hour()).round() as u64), thousands(n.per_hour.round() as u64))
            });
            egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), egui::Id::unique("pi_card_tip"), egui::PopupAnchor::Pointer).show(|ui| {
                ui.label(RichText::new(&name).font(font_bold(13.0)));
                if let Some(over) = &over {
                    ui.label(RichText::new(over).color(GOLD_PALE).font(font(12.0)));
                }
                if places.is_empty() {
                    ui.label(RichText::new("Not set up on this character's colonies").color(MUTED).font(font(12.0)));
                }
                for (line, attention) in &places {
                    ui.label(RichText::new(line).color(if *attention { MISSING_WARN } else { MUTED }).font(font(12.0)));
                }
            });
        }

        // legend: planet types, the ones this chain uses brighter
        let used: HashSet<&String> = pi::raw_needs(nodes).keys().filter_map(|r| pi.raw_planets.get(r)).flatten().collect();
        let lrect = Rect::from_min_size(pos2(rect.left(), rect.bottom()), vec2(rect.width(), legend_h));
        let lp = ui.painter_at(lrect);
        lp.line_segment([lrect.left_top(), lrect.right_top()], Stroke::new(1.0, BORDER));
        let mut x = lrect.left() + 18.0;
        for t in &pi.planet_types {
            let a = if used.contains(t) { 1.0 } else { 0.35 };
            lp.circle_filled(pos2(x + 5.0, lrect.center().y), 5.0, planet_colour(t).gamma_multiply(a));
            let g = lp.layout_no_wrap(t.clone(), font(12.0), MUTED.gamma_multiply(a));
            let gw = g.size().x;
            lp.galley(pos2(x + 15.0, lrect.center().y - g.size().y / 2.0), g, MUTED);
            x += gw + 34.0;
        }
        ui.allocate_rect(lrect, Sense::hover());
    }

    #[allow(clippy::too_many_arguments)]
    fn card(
        &mut self,
        p: &egui::Painter,
        r: Rect,
        z: f32,
        pi: &PiData,
        n: &ChainNode,
        root: bool,
        lit: bool,
        dim: bool,
        act: Option<&colonies::ItemActivity>,
        t: f32,
        moving: bool,
    ) {
        let a = if dim { 0.38 } else { 1.0 };
        shape_fill(p, r, CUT * z, CUT * z, CHARCOAL.gamma_multiply(if dim { 0.7 } else { 1.0 }));
        // a colony is working on it: the gold sweep and a faint cog (factories) or ripple (extractors)
        let running = act.is_some_and(|x| x.running());
        let stalled = act.is_some_and(|x| x.stalled());
        if running && !dim {
            let clip = p.with_clip_rect(r.shrink(1.0).intersect(p.clip_rect()));
            if moving {
                paint_sweep(&clip, r, t);
            }
            let motif = if n.tier == 0 { Motif::Ripple } else { Motif::Cog };
            paint_motif_at(&clip, r, r.right_bottom(), MOTIF_R * z, (CUT * z, CUT * z), motif, t);
        }
        let at = |x: f32, y: f32| r.min + vec2(x, y) * z;
        let name = pi.name(n.item);
        // icon: the item's own, else a tier tile
        let ir = Rect::from_min_size(at(16.0, 14.0), Vec2::splat(34.0 * z));
        if let Some(t) = self.icons.item(n.item) {
            p.image(t.id(), ir, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE.gamma_multiply(a));
        } else {
            p.rect_filled(ir, 7.0 * z, tier_colour(n.tier).gamma_multiply(a));
            p.text(ir.center(), Align2::CENTER_CENTER, format!("P{}", n.tier), font_bold(11.0 * z), Color32::from_rgb(0x1b, 0x14, 0x08).gamma_multiply(a));
        }
        let text_w = (CARD.x - 60.0 - 12.0) * z;
        // long names wrap onto a second line (then the small label moves down)
        let one = p.layout_no_wrap(name.to_string(), font_bold(13.5 * z), TEXT);
        let two_lines = one.size().x > text_w;
        if two_lines {
            let (first, rest) = split_name(p, name, font_bold(13.5 * z), text_w);
            p.text(at(60.0, 17.0), Align2::LEFT_CENTER, first, font_bold(13.5 * z), TEXT.gamma_multiply(a));
            p.text(at(60.0, 33.0), Align2::LEFT_CENTER, elide(p, &rest, font_bold(13.5 * z), text_w), font_bold(13.5 * z), TEXT.gamma_multiply(a));
        } else {
            p.text(at(60.0, 24.0), Align2::LEFT_CENTER, name, font_bold(13.5 * z), TEXT.gamma_multiply(a));
        }
        let label = if root {
            "FINAL PRODUCT".to_string()
        } else if n.tier == 0 {
            "EXTRACT".to_string()
        } else {
            tier_name(n.tier).to_uppercase()
        };
        p.text(at(60.0, if two_lines { 49.0 } else { 41.0 }), Align2::LEFT_CENTER, label, font_bold(10.0 * z), MUTED.gamma_multiply(a));
        // figures: per hour, and facilities
        let fy = if n.tier == 0 { 74.0 } else { 86.0 };
        let g = p.layout_no_wrap(thousands(n.per_hour.round() as u64), font_bold(15.0 * z), GOLD_PALE.gamma_multiply(a));
        let gw = g.size().x;
        p.galley(at(16.0, fy) - vec2(0.0, g.size().y / 2.0), g, GOLD_PALE);
        p.text(at(16.0, fy) + vec2(gw + 4.0 * z, 1.0 * z), Align2::LEFT_CENTER, "/ hour", font(11.5 * z), MUTED.gamma_multiply(a));
        if let Some(f) = n.factory {
            match act {
                Some(x) if x.active > 0 => {
                    // more than the plan needs: say what they really make at full speed
                    let text = match (x.active > n.factories, pi.recipe(n.item)) {
                        (true, Some(s)) => format!("{} running · ~{}/h", x.active, thousands((x.active as f64 * s.out_per_hour()).round() as u64)),
                        (true, None) => format!("{} running", x.active),
                        _ => format!("{} of {} running", x.active, n.factories),
                    };
                    card_status(p, at(CARD.x - 16.0, fy), z, &text, GOLD_PALE.gamma_multiply(a), true)
                }
                Some(x) if x.stalled() => card_status(p, at(CARD.x - 16.0, fy), z, &format!("{} set up, idle", x.set_up), MISSING_WARN.gamma_multiply(a), false),
                _ => {
                    p.text(at(CARD.x - 16.0, fy), Align2::RIGHT_CENTER, format!("{} {}", n.factories, f.label()), font(12.0 * z), MUTED.gamma_multiply(a));
                }
            }
        }
        // raw: how long the soonest extractor has left, or that it's finished. It shares a row with
        // the planet-type dots (up to five), so use the longest wording that clears them.
        if n.tier == 0 {
            let dots = pi.raw_planets.get(&n.item).map_or(0, Vec::len);
            let clear_x = at(22.0 + dots.saturating_sub(1) as f32 * 18.0 + 6.0 + 10.0, 0.0).x;
            let fits = |text: &str| at(CARD.x - 16.0, 0.0).x - status_width(p, z, text) >= clear_x;
            let (options, colour, running): (Vec<String>, Color32, bool) = match act {
                Some(x) if !x.extracting.is_empty() => {
                    let left = short_left(x.extracting[0]);
                    (vec![format!("{left} left"), left], GOLD_PALE, true)
                }
                Some(x) if x.finished > 0 => (vec!["Finished".to_string()], MISSING_WARN, false),
                _ => (vec![], MUTED, false),
            };
            if let Some(text) = options.iter().find(|t| fits(t)).or(options.last()) {
                card_status(p, at(CARD.x - 16.0, 100.0), z, text, colour.gamma_multiply(a), running);
            }
        }
        // raw: planet-type dots
        if n.tier == 0
            && let Some(types) = pi.raw_planets.get(&n.item)
        {
            for (i, t) in types.iter().enumerate() {
                let c = at(22.0 + i as f32 * 18.0, 100.0);
                p.circle_filled(c, 6.0 * z, planet_colour(t).gamma_multiply(a));
                p.circle_stroke(c, 6.0 * z, Stroke::new(1.0, Color32::from_black_alpha(90)));
            }
        }
        let (w, c) = if root {
            (2.0, GOLD)
        } else if lit {
            (1.6, GOLD_PALE)
        } else if stalled {
            (1.2, MISSING_WARN.gamma_multiply(if dim { 0.3 } else { 0.75 }))
        } else {
            (1.2, pale_gold_a(if dim { 45 } else { 110 }))
        };
        shape_stroke(p, r, CUT * z, CUT * z, Stroke::new(w, c));
    }

    // ------------------------------------------------------------------ skill check drawer
    fn drawer(&mut self, ui: &mut Ui, sh: &mut Shared, id: u64, w: &Worked) {
        let name = sh.accounts.iter().find(|a| a.character_id == id).map_or("this character".to_string(), |a| a.name.clone());
        ui.horizontal(|ui| {
            ui.label(RichText::new("Skill check").font(font_bold(16.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(egui::Button::new(RichText::new("×").font(font(18.0)).color(MUTED)).frame(false)).on_hover_text("Close").clicked() {
                    self.drawer = false;
                }
            });
        });
        ui.label(RichText::new(format!("Can {name} hold this plan? Each planet's buildings against the command center their skills allow.")).color(MUTED));
        ui.add_space(10.0);
        let row = |ui: &mut Ui, label: &str, add: &mut dyn FnMut(&mut Ui)| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(label).color(MUTED));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| add(ui));
            });
            ui.add_space(4.0);
        };
        let mut source = self.skills.source;
        row(ui, "Skills from", &mut |ui| {
            skills_from(ui, "pi_skills_from", sh, &mut source);
        });
        if source != self.skills.source {
            match source {
                SkillSource::Character(c) => {
                    if let Some((ccu, ic)) = Self::char_levels(sh, c) {
                        self.skills = Skills { source, ccu, ic, overridden: false };
                    } else {
                        self.skills.source = source;
                    }
                }
                SkillSource::Manual => {
                    self.skills.source = source;
                    self.skills.overridden = false;
                }
            }
        }
        let note = match self.skills.source {
            SkillSource::Character(c) if !sh.has_skills(c) => "This character's skills haven't synced: log them in again, then sync.".to_string(),
            SkillSource::Character(c) if self.skills.overridden => {
                let n = sh.accounts.iter().find(|a| a.character_id == c).map_or("", |a| a.name.as_str());
                format!("Changed by hand: planning ahead of {n}'s real skills.")
            }
            SkillSource::Character(_) => "From your last EVE sync. Change a level to plan training.".to_string(),
            SkillSource::Manual => "Your own levels, for planning.".to_string(),
        };
        ui.label(RichText::new(note).color(MUTED).font(font(11.5)));
        ui.add_space(8.0);
        let (mut ccu, mut ic) = (self.skills.ccu as usize, self.skills.ic as usize);
        let levels = ["0", "1", "2", "3", "4", "5"];
        row(ui, "Command Center Upgrades", &mut |ui| combo(ui, "pi_ccu", 56.0, &mut ccu, &levels));
        row(ui, "Interplanetary Consolidation", &mut |ui| combo(ui, "pi_ic", 56.0, &mut ic, &levels));
        if (ccu as u8, ic as u8) != (self.skills.ccu, self.skills.ic) {
            self.skills.ccu = ccu as u8;
            self.skills.ic = ic as u8;
            self.skills.overridden = matches!(self.skills.source, SkillSource::Character(_));
        }
        let (mut heads, mut margin) = (self.heads as i32, self.link_margin as i32);
        row(ui, "Heads per extractor", &mut |ui| {
            ui.add(egui::DragValue::new(&mut heads).range(1..=10).speed(0.1));
        });
        row(ui, "Room for links", &mut |ui| {
            ui.label("%");
            ui.add(egui::DragValue::new(&mut margin).range(0..=40).speed(0.2));
        });
        if heads as u32 != self.heads || margin as u32 != self.link_margin {
            self.heads = heads as u32;
            self.link_margin = margin as u32;
            self.settings_dirty = true;
        }
        ui.add_space(8.0);
        let need = self.all_planets(sh, id, w);
        let (ok, text) = verdict(w, self.skills.ic, need);
        let (fill, col) = if ok { (Color32::from_rgb(0x1f, 0x2a, 0x1c), OK) } else { (Color32::from_rgb(0x2c, 0x1d, 0x19), MISSING_WARN) };
        egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(12, 9)).corner_radius(frame_radius(4)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).font(font_bold(13.0)).color(col));
        });
        ui.add_space(6.0);
        for (p, f) in w.planets.iter().zip(&w.fits) {
            planet_box(ui, sh, p, f);
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new(format!(
                "Striped = room kept for links ({}%): their real cost depends on how far apart you place buildings.",
                self.link_margin
            ))
            .color(MUTED)
            .font(font(11.5)),
        );
        ui.add_space(8.0);
        egui::CollapsingHeader::new(RichText::new("How this is worked out").color(GOLD_PALE)).id_salt("pi_how").show(ui, |ui| how(ui, &sh.pi));
    }

    // ------------------------------------------------------------------ totals
    fn totals(&mut self, ui: &mut Ui, sh: &mut Shared) {
        struct Prod {
            rate: f64,
            by: Vec<(usize, String, f64)>,
        }
        let mut per: BTreeMap<u32, Prod> = BTreeMap::new();
        let (mut used, mut cap, mut plans, mut running) = (0u32, 0u32, 0usize, 0usize);
        for (i, a) in sh.accounts.iter().enumerate() {
            let (u, c) = self.char_planets(sh, a.character_id);
            used += u;
            cap += c.unwrap_or(0);
            let ps = self.char_plans(a.character_id);
            plans += ps.len();
            running += usize::from(!ps.is_empty());
            for p in ps {
                let made = pi::chain(&sh.pi, p.product, p.rate as f64).first().map_or(0.0, |n| n.per_hour);
                let e = per.entry(p.product).or_insert(Prod { rate: 0.0, by: vec![] });
                e.rate += made;
                e.by.push((i, a.name.clone(), made));
            }
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 40.0;
                big_stat(ui, &per.len().to_string(), "products");
                big_stat(ui, &plans.to_string(), "plans");
                big_stat(ui, &format!("{used} / {cap}"), "planets used");
                big_stat(ui, &format!("{running} / {}", sh.accounts.len()), "characters running PI");
            });
            ui.add_space(22.0);
            if per.is_empty() {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("No PI plans yet").font(font_bold(16.0)));
                    ui.label(RichText::new("Add plans in the Plans tab; everything your characters make adds up here.").color(MUTED));
                });
                return;
            }
            let avail = ui.available_width();
            let cols = ((avail + 16.0) / (300.0 + 16.0)).floor().max(1.0) as usize;
            let w = (avail - 16.0 * (cols - 1) as f32) / cols as f32;
            let items: Vec<(&u32, &Prod)> = per.iter().collect();
            for row in items.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    for (product, prod) in row {
                        let (r, _) = ui.allocate_exact_size(vec2(w, 176.0), Sense::hover());
                        let p = ui.painter();
                        shape_fill(p, r, CUT, CUT, CHARCOAL);
                        shape_stroke(p, r, CUT, CUT, Stroke::new(1.2, pale_gold_a(110)));
                        let tier = sh.pi.tier(**product);
                        let ir = Rect::from_min_size(r.min + vec2(20.0, 18.0), Vec2::splat(34.0));
                        if let Some(t) = self.icons.item(**product) {
                            p.image(t.id(), ir, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
                        } else {
                            p.rect_filled(ir, 7.0, tier_colour(tier));
                            p.text(ir.center(), Align2::CENTER_CENTER, format!("P{tier}"), font_bold(11.0), Color32::from_rgb(0x1b, 0x14, 0x08));
                        }
                        p.text(r.min + vec2(66.0, 28.0), Align2::LEFT_CENTER, sh.pi.name(**product), font_bold(15.0), TEXT);
                        p.text(r.min + vec2(66.0, 45.0), Align2::LEFT_CENTER, tier_name(tier).to_uppercase(), font_bold(10.0), MUTED);
                        let g = p.layout_no_wrap(thousands(prod.rate.round() as u64), font_bold(34.0), GOLD_PALE);
                        let gw = g.size().x;
                        p.galley(r.min + vec2(20.0, 66.0), g, GOLD_PALE);
                        p.text(r.min + vec2(28.0 + gw, 88.0), Align2::LEFT_CENTER, "/ hour", font(13.0), MUTED);
                        let day = prod.rate * 24.0;
                        p.text(
                            r.min + vec2(20.0, 116.0),
                            Align2::LEFT_CENTER,
                            format!("{} a day · {} a month", thousands(day.round() as u64), thousands((day * 30.0).round() as u64)),
                            font(12.5),
                            MUTED,
                        );
                        // who contributes: a bar coloured by character, then a legend
                        let bar = Rect::from_min_size(r.min + vec2(20.0, 132.0), vec2(r.width() - 40.0, 8.0));
                        p.rect_filled(bar, 4.0, Color32::from_rgb(0x14, 0x12, 0x11));
                        let mut x = bar.left();
                        for (ci, _, made) in &prod.by {
                            let bw = bar.width() * (*made / prod.rate.max(1e-9)) as f32;
                            p.rect_filled(Rect::from_min_size(pos2(x, bar.top()), vec2(bw, bar.height())), 4.0, CHAR_COLOURS[ci % CHAR_COLOURS.len()]);
                            x += bw;
                        }
                        let mut lx = bar.left();
                        for (ci, name, made) in &prod.by {
                            p.circle_filled(pos2(lx + 4.5, r.top() + 158.0), 4.5, CHAR_COLOURS[ci % CHAR_COLOURS.len()]);
                            let g = p.layout_no_wrap(format!("{name} · {}/h", thousands(made.round() as u64)), font(12.0), MUTED);
                            let gw = g.size().x;
                            p.galley(pos2(lx + 14.0, r.top() + 158.0 - g.size().y / 2.0), g, MUTED);
                            lx += gw + 30.0;
                        }
                    }
                });
                ui.add_space(16.0);
            }
            ui.label(RichText::new("Planned output from each character's plans.").color(MUTED).font(font(12.0)));
        });
    }

    // ------------------------------------------------------------------ Colonies tab
    /// Every character's colonies, grouped by character, each card leading with its active facilities.
    fn colonies(&mut self, ui: &mut Ui, sh: &mut Shared) {
        let pi = sh.pi.clone();
        if pi.pins.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Update game data to read your colonies").font(font_bold(16.0)).color(GOLD));
                ui.label(RichText::new("This version adds the PI buildings to the game data, so Tetherworks can tell factories, extractors and storage apart.").color(MUTED));
                ui.add_space(10.0);
                if shaped_button(ui, "Update game data", true, 32.0).clicked() {
                    sh.requests.push(Request::BuildGameData);
                }
            });
            return;
        }
        let now = now_secs();
        // read every colony once per frame
        let groups: Vec<Group> = sh
            .accounts
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let list = sh.colonies.get(&a.character_id).map_or(vec![], |v| v.iter().map(|c| (c, colonies::status(&pi, c, now))).collect());
                (i, a, list)
            })
            .collect();
        let all: Vec<&colonies::Status> = groups.iter().flat_map(|g| g.2.iter().map(|(_, s)| s)).collect();
        let facilities: usize = all.iter().map(|s| s.facilities.len()).sum();
        let active: usize = all.iter().map(|s| s.active()).sum();
        let finished: usize = all.iter().map(|s| s.finished()).sum();
        let attention = all.iter().filter(|s| s.needs_attention()).count();
        let next = all.iter().flat_map(|s| s.extractors.iter().map(|e| e.left)).filter(|l| *l > 0).min();
        let mut toggle = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add_space(6.0);
            if all.is_empty() {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("No colonies yet").font(font_bold(16.0)));
                    ui.label(RichText::new("Colonies appear here when your characters sync. Characters need the Planetary Interaction permission, so log in again any that ask for it.").color(MUTED));
                });
                return;
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 40.0;
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(RichText::new(active.to_string()).font(font_bold(30.0)));
                        ui.label(RichText::new(format!("/ {facilities}")).font(font(16.0)).color(MUTED));
                    });
                    ui.label(RichText::new("facilities active").color(MUTED));
                });
                big_stat(ui, &all.len().to_string(), "colonies");
                ui.vertical(|ui| {
                    ui.label(RichText::new(finished.to_string()).font(font_bold(30.0)).color(if finished > 0 { MISSING_WARN } else { TEXT }));
                    ui.label(RichText::new("extractors finished").color(MUTED));
                });
                if let Some(n) = next {
                    big_stat(ui, &short_left(n), "next extractor ends");
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if pill(ui, &format!("Needs attention · {attention}"), if attention > 0 { ATTENTION } else { OK }, self.attention_only).clicked() {
                        self.attention_only = true;
                    }
                    if pill(ui, "All colonies", GOLD, !self.attention_only).clicked() {
                        self.attention_only = false;
                    }
                });
            });
            ui.add_space(4.0);
            ui.label(RichText::new("Factory and storage figures are as of each colony's last visit in EVE; extractor times count down live.").color(MUTED).font(font(12.0)));
            for (i, a, list) in &groups {
                let shown: Vec<&(&Colony, colonies::Status)> = list.iter().filter(|(_, s)| !self.attention_only || s.needs_attention()).collect();
                if self.attention_only && shown.is_empty() {
                    continue;
                }
                ui.add_space(22.0);
                let colour = CHAR_COLOURS[i % CHAR_COLOURS.len()];
                let cap = Self::char_levels(sh, a.character_id).map(|l| pi::planet_cap(l.1));
                let (fa, ft) = list.iter().fold((0, 0), |(x, y), (_, s)| (x + s.active(), y + s.facilities.len()));
                let mut sub = match cap {
                    Some(c) => format!("{} of {c} planets", list.len()),
                    None => format!("{} planets", list.len()),
                };
                if ft > 0 {
                    sub += &format!(" · {fa} of {ft} facilities active");
                }
                let portrait = if sh.test { None } else { self.icons.portrait(a.character_id).cloned() };
                group_header(ui, portrait.as_ref(), colour, &a.name, &sub);
                ui.add_space(12.0);
                if list.is_empty() {
                    let room = cap.map_or(String::new(), |c| format!(" · room for {c} planets"));
                    ui.horizontal(|ui| {
                        ui.add_space(52.0);
                        ui.label(RichText::new(format!("No colonies yet{room}")).color(MUTED).font(font(12.0)));
                    });
                    continue;
                }
                let avail = ui.available_width();
                let cols = ((avail + 16.0) / (290.0 + 16.0)).floor().max(1.0) as usize;
                let w = (avail - 16.0 * (cols - 1) as f32) / cols as f32;
                for row in shown.chunks(cols) {
                    let h = row.iter().map(|(c, s)| colony_height(w, s, self.open_colony == Some(c.planet_id))).fold(0.0, f32::max);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 16.0;
                        for (c, s) in row {
                            let open = self.open_colony == Some(c.planet_id);
                            if colony_card(ui, &pi, c, s, vec2(w, h), open, now).clicked() {
                                toggle = Some(c.planet_id);
                            }
                        }
                    });
                    ui.add_space(16.0);
                }
            }
            ui.add_space(18.0);
            lamp_legend(ui);
            ui.add_space(20.0);
        });
        if let Some(id) = toggle {
            self.open_colony = if self.open_colony == Some(id) { None } else { Some(id) };
        }
    }

    // ------------------------------------------------------------------ Locations tab
    /// One k-space system at a time: its planets in orbit order with the raw materials each type can
    /// have, lit up for a chosen plan.
    fn locations(&mut self, ui: &mut Ui, sh: &mut Shared) {
        let map = sh.map.clone();
        let pi = sh.pi.clone();
        if map.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Update game data to explore systems").font(font_bold(16.0)).color(GOLD));
                ui.label(RichText::new("This version adds EVE's map (systems, planets and security) to the game data.").color(MUTED));
                ui.add_space(10.0);
                if shaped_button(ui, "Update game data", true, 32.0).clicked() {
                    sh.requests.push(Request::BuildGameData);
                }
            });
            return;
        }
        // your colonies: by planet, and how many per system
        let colony_planets: HashSet<u64> = sh.colonies.values().flatten().map(|c| c.planet_id).collect();
        let mut colony_systems: BTreeMap<u32, usize> = BTreeMap::new();
        for c in sh.colonies.values().flatten() {
            *colony_systems.entry(c.system_id).or_default() += 1;
        }
        if self.loc_system.is_none() {
            self.loc_system = colony_systems.keys().next().copied().or(self.pinned.first().copied());
        }
        let mut pick: Option<u32> = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add_space(6.0);
            // search + security toggles
            let te = ui
                .horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let te = ui.add(
                        egui::TextEdit::singleline(&mut self.loc_query).hint_text("Search a system").font(font(14.0)).desired_width(340.0).margin(vec2(10.0, 8.0)),
                    );
                    if te.changed() {
                        self.loc_hi = 0;
                    }
                    ui.add_space(4.0);
                    for (i, b) in map::Band::ALL.into_iter().enumerate() {
                        if pill(ui, b.label(), band_colour(b), self.loc_bands[i]).on_hover_text(if b == map::Band::Wormhole { "Show wormhole systems in the search".to_string() } else { format!("Show {}-sec systems in the search", b.label().to_lowercase()) }).clicked() {
                            self.loc_bands[i] = !self.loc_bands[i];
                        }
                    }
                    te
                })
                .inner;
            let bands: Vec<map::Band> = map::Band::ALL.into_iter().zip(self.loc_bands).filter(|(_, on)| *on).map(|(b, _)| b).collect();
            let found = map.search(&self.loc_query, &bands, 8);
            if !self.loc_query.trim().is_empty() {
                let keys = ui.input(|i| (i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
                if keys.0 {
                    self.loc_hi = (self.loc_hi + 1).min(found.len().saturating_sub(1));
                }
                if keys.1 {
                    self.loc_hi = self.loc_hi.saturating_sub(1);
                }
                if keys.2
                    && let Some(s) = found.get(self.loc_hi)
                {
                    pick = Some(s.id);
                }
                if keys.3 {
                    self.loc_query.clear();
                }
                if pick.is_none() && !self.loc_query.is_empty() {
                    if let Some(id) = suggestions(ui, te.rect, &found, self.loc_hi, &self.loc_query, &bands) {
                        pick = Some(id);
                    }
                    if keys.0 || keys.1 {
                        te.request_focus();
                    }
                }
            }
            // your systems: pinned first, then colony systems
            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                ui.label(RichText::new("Your systems").color(MUTED));
                let colonies_sub = |n: usize| format!("{n} colon{}", if n == 1 { "y" } else { "ies" });
                for id in &self.pinned {
                    if let Some(s) = map.system(*id) {
                        let sub = colony_systems.get(id).map_or(s.label(), |n| colonies_sub(*n));
                        if sys_chip(ui, true, &s.name, &sub, self.loc_system == Some(s.id)).clicked() {
                            pick = Some(s.id);
                        }
                    }
                }
                for (id, n) in colony_systems.iter().filter(|(id, _)| !self.pinned.contains(id)) {
                    if let Some(s) = map.system(*id)
                        && sys_chip(ui, false, &s.name, &colonies_sub(*n), self.loc_system == Some(s.id)).clicked()
                    {
                        pick = Some(s.id);
                    }
                }
                if self.pinned.is_empty() {
                    ui.label(RichText::new("· pin any system to keep it here").color(MUTED).font(font(12.0)));
                }
            });
            let Some(sys) = self.loc_system.and_then(|id| map.system(id)) else {
                ui.add_space(50.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Search a system to see its planets").font(font_bold(16.0)));
                    ui.label(RichText::new("Each planet shows the raw materials its type can have. Pick a plan to light up what it needs.").color(MUTED));
                });
                return;
            };
            // header: name, security, region, pin
            ui.add_space(24.0);
            let mine = sys.planets.iter().filter(|p| colony_planets.contains(&(p.id as u64))).count();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                ui.label(RichText::new(&sys.name).font(font_bold(28.0)));
                ui.label(RichText::new(sys.label()).font(font_bold(18.0)).color(sys_colour(sys)));
                let mut sub = format!("{} · {} planets", sys.region, sys.planets.len());
                if mine > 0 {
                    sub += &format!(" · {mine} of yours");
                }
                ui.label(RichText::new(sub).color(MUTED));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(10.0);
                    let pinned = self.pinned.contains(&sys.id);
                    if pin_button(ui, pinned).clicked() {
                        if pinned {
                            self.pinned.retain(|p| *p != sys.id);
                        } else {
                            self.pinned.push(sys.id);
                        }
                        self.settings_dirty = true;
                    }
                });
            });
            // which raws the chosen plan needs
            let plans: Vec<(u64, String)> = self.all_plans(sh);
            if self.loc_plan.is_some_and(|id| !plans.iter().any(|(p, _)| *p == id)) {
                self.loc_plan = None;
            }
            let need: Vec<u32> = self
                .loc_plan
                .and_then(|id| self.plans.values().flatten().find(|p| p.id == id))
                .map(|p| pi::raw_needs(&pi::chain(&pi, p.product, p.rate as f64)).into_keys().collect())
                .unwrap_or_default();
            let raws_of = |kind: &str| -> Vec<u32> {
                let mut v: Vec<u32> = pi.raw_planets.iter().filter(|(_, ps)| ps.iter().any(|p| p == kind)).map(|(r, _)| *r).collect();
                v.sort_by(|a, b| pi.name(*a).cmp(pi.name(*b)));
                v
            };
            let lit = |kind: &str| need.iter().any(|r| pi.raw_planets.get(r).is_some_and(|ps| ps.iter().any(|p| p == kind)));
            // the orbit strip
            ui.add_space(10.0);
            orbit_strip(ui, sys, &colony_planets, &need, &lit);
            // light up raws for…
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                ui.label(RichText::new("Light up raws for").color(MUTED));
                if sys_chip(ui, false, "None", "", self.loc_plan.is_none()).clicked() {
                    self.loc_plan = None;
                }
                for (id, name) in &plans {
                    if sys_chip(ui, false, name, "", self.loc_plan == Some(*id)).clicked() {
                        self.loc_plan = Some(*id);
                    }
                }
                if plans.is_empty() {
                    ui.label(RichText::new("· add plans in the Plans tab").color(MUTED).font(font(12.0)));
                }
            });
            if !need.is_empty() {
                let have: HashSet<u32> = sys.planets.iter().flat_map(|p| raws_of(&p.kind)).collect();
                let missing: Vec<&str> = need.iter().filter(|r| !have.contains(r)).map(|r| pi.name(*r)).collect();
                let plan_name = plans.iter().find(|(p, _)| Some(*p) == self.loc_plan).map_or("", |(_, n)| n.as_str());
                let (title, sub, ok) = if missing.is_empty() {
                    (format!("{} has all {} raws for {plan_name}", sys.name, need.len()), need.iter().map(|r| pi.name(*r)).collect::<Vec<_>>().join(" · "), true)
                } else {
                    (
                        format!("{} has {} of {} raws for {plan_name} · missing {}", sys.name, need.len() - missing.len(), need.len(), missing.join(", ")),
                        "You'd haul the missing raws in, or make those steps elsewhere.".to_string(),
                        false,
                    )
                };
                ui.add_space(10.0);
                verdict_box(ui, &title, &sub, ok);
            }
            // planet cards
            ui.add_space(16.0);
            let avail = ui.available_width();
            let cols = ((avail + 16.0) / (250.0 + 16.0)).floor().max(1.0) as usize;
            let w = (avail - 16.0 * (cols - 1) as f32) / cols as f32;
            let cards: Vec<(String, &map::Planet, Vec<u32>)> = sys.planets.iter().map(|p| (sys.planet_name(p), p, raws_of(&p.kind))).collect();
            for row in cards.chunks(cols) {
                let h = row.iter().map(|(_, _, raws)| planet_card_height(ui, &pi, raws, w)).fold(0.0, f32::max);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    for (name, p, raws) in row {
                        let state = if need.is_empty() { None } else { Some(lit(&p.kind)) };
                        planet_card(ui, &pi, name, p, raws, &need, colony_planets.contains(&(p.id as u64)), state, vec2(w, h));
                    }
                });
                ui.add_space(16.0);
            }
            ui.add_space(6.0);
            ui.label(RichText::new("Raw materials each planet type can have, from EVE's game data. How rich a planet is only shows when you scan it in game.").color(MUTED).font(font(12.0)));
            ui.add_space(20.0);
        });
        if let Some(id) = pick {
            self.loc_system = Some(id);
            self.loc_query.clear();
            self.settings_dirty = true;
        }
    }

    /// Every plan, across characters, for the Locations highlight (names made unique with the character's).
    fn all_plans(&self, sh: &Shared) -> Vec<(u64, String)> {
        let mut out: Vec<(u64, String, String)> = Vec::new();
        for a in sh.accounts.iter() {
            for p in self.char_plans(a.character_id) {
                out.push((p.id, self.plan_name(&sh.pi, p), a.name.clone()));
            }
        }
        let names: Vec<String> = out.iter().map(|(_, n, _)| n.clone()).collect();
        let mut seen: Vec<String> = Vec::new();
        out.into_iter()
            .filter_map(|(id, n, who)| {
                let label = if names.iter().filter(|x| **x == n).count() > 1 { format!("{n} · {who}") } else { n };
                if seen.contains(&label) {
                    return None; // the same product twice for one character: one chip is enough
                }
                seen.push(label.clone());
                Some((id, label))
            })
            .collect()
    }

    // ------------------------------------------------------------------ dialogs
    fn product_dialog(&mut self, ctx: &egui::Context, sh: &mut Shared) {
        let Dialog::Product { search, change, focus } = &mut self.dialog else { return };
        let mut picked: Option<u32> = None;
        let mut close = false;
        let r = egui::Modal::new(egui::Id::unique("pi_product")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.label(RichText::new(if change.is_some() { "Change product" } else { "New PI plan" }).font(font_bold(16.0)));
            ui.label(RichText::new("What should this character make?").color(MUTED));
            ui.add_space(8.0);
            let te = ui.add(egui::TextEdit::singleline(search).hint_text("Search, e.g. Robotics, Coolant…").desired_width(f32::INFINITY));
            if *focus {
                te.request_focus();
                *focus = false;
            }
            ui.add_space(6.0);
            let q = search.to_lowercase();
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                let mut last_tier = 99;
                for id in sh.pi.products() {
                    let name = sh.pi.name(id);
                    if !q.is_empty() && !name.to_lowercase().contains(&q) {
                        continue;
                    }
                    let t = sh.pi.tier(id);
                    if t != last_tier {
                        last_tier = t;
                        ui.add_space(4.0);
                        ui.label(RichText::new(format!("P{t} · {}", tier_name(t))).font(font_bold(11.0)).color(GOLD_PALE));
                    }
                    if ui.selectable_label(false, name).clicked() {
                        picked = Some(id);
                    }
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if r.should_close() {
            close = true;
        }
        if let (Some(product), Some(Sel::Character(cid))) = (picked, self.sel) {
            let change = *change;
            let v = self.plans.entry(cid).or_default();
            match change.and_then(|id| v.iter_mut().find(|p| p.id == id)) {
                Some(p) => {
                    p.product = product;
                    p.name.clear();
                }
                None => {
                    let id = self.next_id;
                    self.next_id += 1;
                    let rate = sh.pi.recipe(product).map_or(1, |s| s.out_per_hour().round().max(1.0) as u32);
                    v.push(Plan { id, product, rate, name: String::new() });
                    self.plan = Some(id);
                }
            }
            self.view.fit = true;
            self.save_plans();
            close = true;
        }
        if close {
            self.dialog = Dialog::None;
        }
    }

    /// From the Industry Planner: plan making a PI product for one of your characters. Lists any
    /// plans for it you already have, with Open.
    fn plan_with_pi_dialog(&mut self, ctx: &egui::Context, sh: &mut Shared) {
        let Dialog::PlanWithPi { product, qty, character, rate } = self.dialog else { return };
        let (mut character, mut rate) = (character, rate);
        let name = sh.pi.name(product).to_string();
        // each character's planets used / allowed, for the chips
        let chips: Vec<(u64, String, String, bool)> = sh
            .accounts
            .iter()
            .map(|a| {
                let (used, cap) = self.char_planets(sh, a.character_id);
                let sub = cap.map_or(format!("{used} planets"), |c| format!("{used} of {c} planets"));
                (a.character_id, a.name.clone(), sub, cap.is_some_and(|c| used >= c))
            })
            .collect();
        let existing: Vec<(u64, u64, String, u32)> = sh
            .accounts
            .iter()
            .flat_map(|a| self.plans.get(&a.character_id).into_iter().flatten().filter(|p| p.product == product).map(|p| (a.character_id, p.id, a.name.clone(), p.rate)))
            .collect();
        let (mut create, mut open, mut close) = (false, None, false);
        let r = egui::Modal::new(egui::Id::unique("pi_plan_with_pi")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(RichText::new(format!("Plan {name} with PI")).font(font_bold(17.0)));
            ui.label(RichText::new(format!("{} for your Industry Planner plan", thousands(qty))).color(MUTED));
            for (cid, pid, who, r) in &existing {
                ui.add_space(8.0);
                egui::Frame::new().fill(Color32::from_rgb(0x1b, 0x19, 0x18)).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("Already planned: {name} · {who} · {r}/hour")).color(MUTED));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if shaped_button(ui, "Open", false, 26.0).clicked() {
                                open = Some((*cid, *pid));
                            }
                        });
                    });
                });
            }
            ui.add_space(10.0);
            ui.label(RichText::new("Character").color(MUTED).font(font(12.0)));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                for (i, (cid, who, sub, full)) in chips.iter().enumerate() {
                    let on = character == Some(*cid);
                    let portrait = if sh.test { None } else { self.icons.portrait(*cid).cloned() };
                    if chip(ui, portrait.as_ref(), CHAR_COLOURS[i % CHAR_COLOURS.len()], who, sub, *full, on).clicked() {
                        character = Some(*cid);
                    }
                }
            });
            ui.add_space(10.0);
            ui.label(RichText::new("Rate").color(MUTED).font(font(12.0)));
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut rate).range(1..=100_000).speed(0.2));
                let days = (qty as f64 / rate.max(1) as f64 / 24.0).ceil().max(1.0) as u64;
                ui.label(RichText::new(format!("per hour · makes {} in about {days} day{}", thousands(qty), if days == 1 { "" } else { "s" })).color(MUTED));
            });
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled_ui(character.is_some(), |ui| shaped_button(ui, "Create plan", true, 32.0)).inner.clicked() {
                    create = true;
                }
                if shaped_button(ui, "Cancel", false, 32.0).clicked() {
                    close = true;
                }
            });
        });
        if let Dialog::PlanWithPi { character: c, rate: r, .. } = &mut self.dialog {
            (*c, *r) = (character, rate);
        }
        if let Some((cid, pid)) = open {
            self.select(Some(Sel::Character(cid)), sh);
            self.plan = Some(pid);
            close = true;
        }
        if create && let Some(cid) = character {
            self.select(Some(Sel::Character(cid)), sh);
            let id = self.next_id;
            self.next_id += 1;
            self.plans.entry(cid).or_default().push(Plan { id, product, rate, name: String::new() });
            self.plan = Some(id);
            self.view.fit = true;
            self.save_plans();
            close = true;
        }
        if close || r.should_close() {
            self.dialog = Dialog::None;
        }
    }

    fn other_dialogs(&mut self, ctx: &egui::Context) {
        let Some(Sel::Character(cid)) = self.sel else {
            self.dialog = Dialog::None;
            return;
        };
        match &mut self.dialog {
            Dialog::Rename { id, name, focus } => {
                let (id, mut done, mut close) = (*id, false, false);
                let r = egui::Modal::new(egui::Id::unique("pi_rename")).show(ctx, |ui| {
                    ui.set_width(360.0);
                    ui.label(RichText::new("Rename plan").font(font_bold(16.0)));
                    ui.label(RichText::new("Leave empty to use the product's name.").color(MUTED));
                    ui.add_space(6.0);
                    let te = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                    if *focus {
                        te.request_focus();
                        *focus = false;
                    }
                    if te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        done = true;
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Save").clicked() {
                            done = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
                if done {
                    let n = name.trim().to_string();
                    if let Some(p) = self.plans.get_mut(&cid).and_then(|v| v.iter_mut().find(|p| p.id == id)) {
                        p.name = n;
                    }
                    self.save_plans();
                    close = true;
                }
                if close || r.should_close() {
                    self.dialog = Dialog::None;
                }
            }
            Dialog::Delete { id } => {
                let (id, mut yes, mut close) = (*id, false, false);
                let r = egui::Modal::new(egui::Id::unique("pi_delete")).show(ctx, |ui| {
                    ui.set_width(340.0);
                    ui.label(RichText::new("Delete this plan?").font(font_bold(16.0)));
                    ui.label(RichText::new("This can't be undone.").color(MUTED));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(RichText::new("Delete").color(MISSING_WARN)).clicked() {
                            yes = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
                if yes {
                    if let Some(v) = self.plans.get_mut(&cid) {
                        v.retain(|p| p.id != id);
                    }
                    if self.plan == Some(id) {
                        self.plan = self.char_plans(cid).first().map(|p| p.id);
                        self.view.fit = true;
                    }
                    self.save_plans();
                    close = true;
                }
                if close || r.should_close() {
                    self.dialog = Dialog::None;
                }
            }
            _ => {}
        }
    }
}

/// Whether the plan fits, and the sentence saying so. `need`: planets for all the character's
/// plans together, sharing where they can.
fn verdict(w: &Worked, ic: u8, need: u32) -> (bool, String) {
    let cap = pi::planet_cap(ic);
    let over = w.fits.iter().any(|f| !f.fits());
    if !over && need <= cap {
        (true, format!("Fits · {need} of {cap} planets with all your plans"))
    } else if need > cap {
        (false, format!("Needs {need} planets with all your plans, can run {cap}"))
    } else {
        (false, "A planet is over its command center".to_string())
    }
}

/// Splits a name at the last space that fits on the first line.
fn split_name(p: &egui::Painter, name: &str, f: egui::FontId, max_w: f32) -> (String, String) {
    let words: Vec<&str> = name.split(' ').collect();
    for i in (1..words.len()).rev() {
        let first = words[..i].join(" ");
        if p.layout_no_wrap(first.clone(), f.clone(), TEXT).size().x <= max_w {
            return (first, words[i..].join(" "));
        }
    }
    (name.to_string(), String::new())
}

/// How wide [`card_status`] draws `text` (dot included).
fn status_width(p: &egui::Painter, z: f32, text: &str) -> f32 {
    p.layout_no_wrap(text.to_string(), font(12.0 * z), TEXT).size().x + 14.0 * z
}

/// A card's status line, right-aligned at `right`: a dot (filled = running, ring = needs attention) and the text.
fn card_status(p: &egui::Painter, right: Pos2, z: f32, text: &str, colour: Color32, running: bool) {
    let g = p.layout_no_wrap(text.to_string(), font(12.0 * z), colour);
    let gw = g.size().x;
    p.galley(pos2(right.x - gw, right.y - g.size().y / 2.0), g, colour);
    let c = pos2(right.x - gw - 9.0 * z, right.y);
    if running {
        p.circle_filled(c, 5.5 * z, GOLD.gamma_multiply(0.18));
        p.circle_filled(c, 3.5 * z, GOLD);
    } else {
        p.circle_stroke(c, 3.0 * z, Stroke::new(1.5 * z.max(0.6), colour));
    }
}

fn initials(name: &str) -> String {
    name.split_whitespace().take(2).filter_map(|w| w.chars().next()).collect::<String>().to_uppercase()
}

// ----------------------------------------------------------------------------- small painted widgets
/// A character's portrait in a ring of their colour, or their initials on it until it loads.
fn character_face(p: &egui::Painter, c: Pos2, r: f32, portrait: Option<&TextureHandle>, colour: Color32, name: &str) {
    match portrait {
        Some(t) => {
            circle_image(p, c, r - 1.0, t.id());
            p.circle(c, r - 1.0, Color32::TRANSPARENT, Stroke::new(2.0, colour));
        }
        None => {
            p.circle_filled(c, r - 2.0, colour);
            p.text(c, Align2::CENTER_CENTER, initials(name), font_bold(12.0), Color32::from_rgb(0x1b, 0x14, 0x08));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn chip(ui: &mut Ui, portrait: Option<&TextureHandle>, colour: Color32, name: &str, sub: &str, warn: bool, on: bool) -> egui::Response {
    let sub_g = ui.painter().layout_no_wrap(sub.to_string(), font(11.5), MUTED);
    let name_g = ui.painter().layout_no_wrap(name.to_string(), font_bold(13.0), TEXT);
    let w = 56.0 + sub_g.size().x.max(name_g.size().x) + 16.0;
    let (r, resp) = ui.allocate_exact_size(vec2(w, 50.0), Sense::click());
    let p = ui.painter();
    shape_fill(p, r, 6.0, 6.0, CHARCOAL);
    let stroke = if on {
        Stroke::new(2.0, GOLD)
    } else if resp.hovered() {
        Stroke::new(1.0, GOLD_PALE)
    } else {
        Stroke::new(1.0, Color32::from_rgb(0x4a, 0x44, 0x3e))
    };
    shape_stroke(p, r, 6.0, 6.0, stroke);
    let c = pos2(r.left() + 25.0, r.center().y);
    character_face(p, c, 19.0, portrait, colour, name);
    p.galley(pos2(r.left() + 50.0, r.top() + 8.0), name_g, TEXT);
    p.galley(pos2(r.left() + 50.0, r.top() + 27.0), sub_g, if warn { MISSING_WARN } else { MUTED });
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

fn plan_card(ui: &mut Ui, title: &str, sub: &str, ok: bool, on: bool) -> egui::Response {
    let sub_g = ui.painter().layout_no_wrap(sub.to_string(), font(11.5), MUTED);
    let w = (sub_g.size().x + 44.0).max(180.0);
    let (r, resp) = ui.allocate_exact_size(vec2(w, 48.0), Sense::click());
    let p = ui.painter();
    shape_fill(p, r, 6.0, 6.0, if on { CHARCOAL } else { SLOT });
    let stroke = if on {
        Stroke::new(1.5, GOLD_PALE)
    } else if resp.hovered() {
        Stroke::new(1.0, GOLD_PALE)
    } else {
        Stroke::new(1.0, BORDER)
    };
    shape_stroke(p, r, 6.0, 6.0, stroke);
    p.text(pos2(r.left() + 14.0, r.top() + 15.0), Align2::LEFT_CENTER, elide(p, title, font_bold(13.0), w - 28.0), font_bold(13.0), TEXT);
    p.circle_filled(pos2(r.left() + 17.5, r.top() + 33.0), 3.5, if ok { OK } else { MISSING_WARN });
    p.galley(pos2(r.left() + 27.0, r.top() + 33.0 - sub_g.size().y / 2.0), sub_g, MUTED);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text("Right-click to rename or delete")
}

fn add_card(ui: &mut Ui) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(170.0, 48.0), Sense::click());
    let p = ui.painter();
    let c = if resp.hovered() { GOLD } else { Color32::from_rgb(0x6b, 0x54, 0x20) };
    let pts = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
    p.extend(egui::Shape::dashed_line(&pts, Stroke::new(1.5, c), 5.0, 4.0));
    p.text(r.center(), Align2::CENTER_CENTER, "+ Add plan", font_bold(13.0), GOLD_PALE);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

fn pill(ui: &mut Ui, label: &str, dot: Color32, on: bool) -> egui::Response {
    let g = ui.painter().layout_no_wrap(label.to_string(), font_bold(13.0), TEXT);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 40.0, 34.0), Sense::click());
    let p = ui.painter();
    shape_fill(p, r, 6.0, 6.0, CHARCOAL);
    shape_stroke(p, r, 6.0, 6.0, Stroke::new(1.0, if on || resp.hovered() { GOLD_PALE } else { Color32::from_rgb(0x4a, 0x44, 0x3e) }));
    p.circle_filled(pos2(r.left() + 16.0, r.center().y), 4.0, dot);
    p.galley(pos2(r.left() + 28.0, r.center().y - g.size().y / 2.0), g, TEXT);
    resp
}

fn stat(ui: &mut Ui, n: u64, label: &str) {
    ui.label(RichText::new(label).color(MUTED));
    ui.label(RichText::new(thousands(n)).font(font_bold(13.0)));
}

fn big_stat(ui: &mut Ui, value: &str, label: &str) {
    ui.vertical(|ui| {
        ui.label(RichText::new(value).font(font_bold(30.0)));
        ui.label(RichText::new(label).color(MUTED));
    });
}

fn planet_box(ui: &mut Ui, sh: &Shared, p: &pi::PlanetPlan, f: &pi::Fit) {
    egui::Frame::new().fill(CHARCOAL).inner_margin(egui::Margin::symmetric(12, 10)).corner_radius(frame_radius(4)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(&p.name).font(font_bold(13.5)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (t, c) = if !f.fits() {
                    ("Over", MISSING_WARN)
                } else if f.tight() {
                    ("Fits, tight", ATTENTION)
                } else {
                    ("Fits", OK)
                };
                ui.label(RichText::new(t).font(font_bold(12.0)).color(c));
            });
        });
        let any = p.types.is_empty() || p.types.len() >= sh.pi.planet_types.len();
        let what = if p.raws.is_empty() {
            if any { "Any planet type".to_string() } else { p.types.join(" or ") }
        } else {
            let raws: Vec<&str> = p.raws.iter().map(|r| sh.pi.name(*r)).collect();
            format!("{} · {}", raws.join(" + "), if p.types.is_empty() { "no shared planet type".to_string() } else { p.types.join(", ") })
        };
        ui.label(RichText::new(what).color(MUTED).font(font(11.5)));
        ui.label(RichText::new(p.summary()).color(MUTED).font(font(11.5)));
        ui.add_space(4.0);
        meter(ui, "CPU", f.used.cpu, f.with_links.cpu, f.cap.cpu, "");
        meter(ui, "Power", f.used.pg, f.with_links.pg, f.cap.pg, " MW");
    });
    ui.add_space(8.0);
}

fn meter(ui: &mut Ui, label: &str, used: u32, with_links: u32, cap: u32, unit: &str) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
    let p = ui.painter();
    p.text(row.left_center(), Align2::LEFT_CENTER, label, font(11.5), MUTED);
    p.text(row.right_center(), Align2::RIGHT_CENTER, format!("{} / {}{unit}", thousands(with_links as u64), thousands(cap as u64)), font(11.5), if with_links > cap { MISSING_WARN } else { MUTED });
    ui.add_space(2.0);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, 3.0, Color32::from_rgb(0x14, 0x12, 0x11));
    let over = with_links > cap;
    let frac = |v: u32| (v as f32 / cap.max(1) as f32).min(1.0);
    let uw = r.width() * frac(used);
    let lw = (r.width() * frac(with_links) - uw).max(0.0);
    let main = if over { MISSING_WARN } else { GOLD };
    p.rect_filled(Rect::from_min_size(r.min, vec2(uw, r.height())), 3.0, main);
    // striped margin for links
    let lr = Rect::from_min_size(r.min + vec2(uw, 0.0), vec2(lw, r.height()));
    p.rect_filled(lr, 0.0, if over { MISSING_WARN.gamma_multiply(0.6) } else { Color32::from_rgb(0x3a, 0x2f, 0x1a) });
    let pp = ui.painter_at(lr);
    let mut x = lr.left() - r.height();
    while x < lr.right() {
        pp.line_segment([pos2(x, lr.bottom()), pos2(x + r.height(), lr.top())], Stroke::new(1.5, Color32::from_rgb(0x6b, 0x54, 0x20)));
        x += 6.0;
    }
    ui.add_space(5.0);
}

/// The sums behind the chain, and which figures are built-in.
fn how(ui: &mut Ui, pi: &PiData) {
    let small = |ui: &mut Ui, t: String| {
        ui.label(RichText::new(t).color(MUTED).font(font(12.0)));
    };
    small(ui, "Each step: facilities = the rate needed ÷ what one facility makes per hour, rounded up. Inputs needed = facilities × what one facility uses per hour.".into());
    let mut seen = std::collections::BTreeSet::new();
    for s in &pi.schematics {
        if seen.insert(s.factory) {
            let ins: Vec<String> = s.inputs.iter().map(|(_, q)| thousands(*q as u64)).collect();
            small(ui, format!("A {} facility, e.g. {}: {} in → {} out every {}.", s.factory.label(), s.name, ins.join(" + "), s.output_qty, duration(s.cycle as f64)));
        }
    }
    small(ui, "Raw materials show what's needed per hour; how much each extractor head pulls depends on the planet's resource spots, which EVE doesn't publish.".into());
    small(ui, "Planets: raw materials in pairs that share a planet type (one extraction planet each, with the basic facilities refining them), plus one factory planet for the advanced and high-tech steps.".into());
    let b = &pi.buildings;
    small(
        ui,
        format!(
            "CPU / power: extractor {}/{}, head {}/{}, basic {}/{}, advanced {}/{}, high-tech {}/{}, launchpad {}/{}, storage {}/{}.",
            b.ecu.cpu, b.ecu.pg, b.head.cpu, b.head.pg, b.basic.cpu, b.basic.pg, b.advanced.cpu, b.advanced.pg, b.high_tech.cpu, b.high_tech.pg, b.launchpad.cpu, b.launchpad.pg, b.storage.cpu, b.storage.pg
        ),
    );
    if !pi.builtin.is_empty() {
        small(ui, format!("Built-in values (not in EVE's game data): {}.", pi.builtin.join(", ")));
    }
}

fn no_data(ui: &mut Ui, sh: &mut Shared) {
    ui.add_space(40.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new("Planetary Interaction needs updated game data").font(font_bold(16.0)).color(GOLD));
        ui.label(RichText::new("PI schematics and planet types are added to the game data from this version.").color(MUTED));
        ui.add_space(10.0);
        if shaped_button(ui, "Download game data", true, 32.0).clicked() {
            sh.requests.push(Request::BuildGameData);
        }
    });
}

// ----------------------------------------------------------------------------- Colonies widgets
fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Extractor time left: "Finished", "5h left", "2d 4h left".
fn left_text(secs: i64) -> String {
    if secs <= 0 { "Finished".into() } else { format!("{} left", short_left(secs)) }
}

/// "3h ago", "2d ago", "just now".
fn ago(secs: i64) -> String {
    if secs < 3600 {
        "just now".into()
    } else if secs < 86400 {
        format!("{}h ago", secs / 3600)
    } else {
        format!("{}d ago", secs / 86400)
    }
}

const LAMP: f32 = 14.0;
const LAMP_GAP: f32 = 6.0;
const IDLE_RING: Color32 = Color32::from_rgb(0x6b, 0x60, 0x55);
const TRACK: Color32 = Color32::from_rgb(0x14, 0x12, 0x11);
const STORE_FILL: Color32 = Color32::from_rgb(0x8a, 0x7a, 0x5a);

/// A facility lamp: square = basic, round = advanced, diamond = high-tech; lit when active.
fn lamp(p: &egui::Painter, r: Rect, kind: pi::Factory, active: bool) {
    let c = r.center();
    if active {
        p.circle_filled(c, LAMP * 0.85, Color32::from_rgba_unmultiplied(0xff, 0xae, 0x00, 28));
    }
    let (fill, stroke) = if active { (GOLD, Stroke::NONE) } else { (Color32::TRANSPARENT, Stroke::new(1.5, IDLE_RING)) };
    match kind {
        pi::Factory::Basic => {
            p.rect(r.shrink(if active { 0.0 } else { 0.75 }), 3.0, fill, stroke, egui::StrokeKind::Middle);
        }
        pi::Factory::Advanced => {
            p.circle(c, LAMP / 2.0 - if active { 0.0 } else { 0.75 }, fill, stroke);
        }
        pi::Factory::HighTech => {
            let h = LAMP / 2.0 + 0.5;
            let pts = vec![pos2(c.x, c.y - h), pos2(c.x + h, c.y), pos2(c.x, c.y + h), pos2(c.x - h, c.y)];
            p.add(egui::Shape::convex_polygon(pts, fill, stroke));
        }
    }
}

fn lamps_per_row(w: f32) -> usize {
    (((w - 36.0 + LAMP_GAP) / (LAMP + LAMP_GAP)).floor() as usize).max(1)
}

/// Card height for a colony at width `w` (open = facilities listed).
fn colony_height(w: f32, s: &colonies::Status, open: bool) -> f32 {
    let rows = s.facilities.len().div_ceil(lamps_per_row(w)).max(1) as f32;
    let mut h = 104.0 + rows * (LAMP + LAMP_GAP) - LAMP_GAP + 12.0 + 30.0;
    h += if s.extractors.is_empty() { 26.0 } else { s.extractors.len() as f32 * 36.0 };
    if s.storage.is_some() {
        h += 36.0;
    }
    if open {
        h += 14.0 + s.facilities.len().max(1) as f32 * 24.0;
    }
    h + 4.0
}

/// A label on the left, a value on the right, and a thin bar under them.
#[allow(clippy::too_many_arguments)]
fn bar_row(p: &egui::Painter, left: f32, right: f32, y: f32, label: &str, value: &str, value_c: Color32, frac: f32, bar_c: Color32) {
    p.text(pos2(left, y + 7.0), Align2::LEFT_CENTER, label, font(11.5), MUTED);
    p.text(pos2(right, y + 7.0), Align2::RIGHT_CENTER, value, font_bold(11.5), value_c);
    let track = Rect::from_min_max(pos2(left, y + 17.0), pos2(right, y + 23.0));
    p.rect_filled(track, 3.0, TRACK);
    if frac > 0.0 {
        p.rect_filled(Rect::from_min_size(track.min, vec2(track.width() * frac.clamp(0.0, 1.0), track.height())), 3.0, bar_c);
    }
}

fn colony_card(ui: &mut Ui, pi: &PiData, c: &Colony, s: &colonies::Status, size: Vec2, open: bool, now: i64) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter_at(r.expand(2.0));
    shape_fill(&p, r, CUT, CUT, CHARCOAL);
    let stroke = if open {
        Stroke::new(1.8, GOLD)
    } else if resp.hovered() {
        Stroke::new(1.4, GOLD_PALE)
    } else {
        Stroke::new(1.2, pale_gold_a(76))
    };
    shape_stroke(&p, r, CUT, CUT, stroke);
    let (l, rt) = (r.left() + 18.0, r.right() - 18.0);
    // header: planet, type, last visit, state
    let g = pos2(l + 17.0, r.top() + 33.0);
    let pc = planet_colour(&c.planet_type);
    p.circle_filled(g, 17.0, pc);
    p.circle_filled(g + vec2(4.0, 4.0), 13.0, Color32::from_black_alpha(60));
    p.circle_filled(g - vec2(5.0, 5.0), 5.0, Color32::from_white_alpha(40));
    let (state, sc) = if s.finished() > 0 {
        (if s.finished() > 1 { format!("{} extractors finished", s.finished()) } else { "Extractor finished".to_string() }, MISSING_WARN)
    } else if s.idle() > 0 {
        (format!("{} idle", s.idle()), ATTENTION)
    } else if s.full() >= colonies::FULL {
        ("Storage full".to_string(), ATTENTION)
    } else {
        ("All running".to_string(), OK)
    };
    let sg = p.layout_no_wrap(state, font_bold(11.5), sc);
    let pill = Rect::from_min_size(pos2(rt - sg.size().x - 16.0, r.top() + 22.0), vec2(sg.size().x + 16.0, 22.0));
    p.rect_filled(pill, 11.0, Color32::from_rgb(0x1b, 0x19, 0x18));
    p.galley(pill.center() - sg.size() / 2.0, sg, sc);
    let name_w = pill.left() - (l + 44.0) - 8.0;
    p.text(pos2(l + 44.0, r.top() + 25.0), Align2::LEFT_CENTER, elide(&p, &c.name, font_bold(14.0), name_w), font_bold(14.0), TEXT);
    p.text(pos2(l + 44.0, r.top() + 43.0), Align2::LEFT_CENTER, format!("{} · seen {}", c.planet_type, ago(now - c.last_update)), font(11.5), MUTED);
    // active facilities: the big number, then the lamps
    let big = p.layout_no_wrap(s.active().to_string(), font_bold(30.0), GOLD_PALE);
    let bw = big.size().x;
    p.galley(pos2(l, r.top() + 64.0), big, GOLD_PALE);
    let of = if s.facilities.is_empty() { "facilities · none set up".to_string() } else { format!("of {} facilities active", s.facilities.len()) };
    p.text(pos2(l + bw + 8.0, r.top() + 84.0), Align2::LEFT_CENTER, of, font(13.0), MUTED);
    let per = lamps_per_row(r.width());
    let mut y = r.top() + 104.0;
    for (i, f) in s.facilities.iter().enumerate() {
        let (row, col) = (i / per, i % per);
        let lr = Rect::from_min_size(pos2(l + col as f32 * (LAMP + LAMP_GAP), y + row as f32 * (LAMP + LAMP_GAP)), Vec2::splat(LAMP));
        lamp(&p, lr, f.kind, f.active);
    }
    y += s.facilities.len().div_ceil(per).max(1) as f32 * (LAMP + LAMP_GAP) - LAMP_GAP + 12.0;
    // what it's making
    let making: Vec<&str> = s.making().iter().map(|m| pi.name(*m)).collect();
    let make = if making.is_empty() { "Nothing running".to_string() } else { format!("Making {}", making.join(", ")) };
    p.text(pos2(l, y + 9.0), Align2::LEFT_CENTER, elide(&p, &make, font(12.5), rt - l), font(12.5), if making.is_empty() { MUTED } else { TEXT });
    y += 30.0;
    // extractors, only where there are some
    if s.extractors.is_empty() {
        p.text(pos2(l, y + 10.0), Align2::LEFT_CENTER, "No extractors · factory planet", font(11.5), MUTED);
        y += 26.0;
    }
    for e in &s.extractors {
        let (vc, bc) = if e.left <= 0 {
            (MISSING_WARN, MISSING_WARN)
        } else if e.left < 86400 {
            (ATTENTION, ATTENTION)
        } else {
            (TEXT, GOLD)
        };
        let what = e.product.map_or("Extracting".to_string(), |m| format!("Extracting {}", pi.name(m)));
        bar_row(&p, l, rt, y, &what, &left_text(e.left), vc, e.left as f32 / e.total.max(1) as f32, bc);
        y += 36.0;
    }
    // storage
    if s.storage.is_some() {
        let full = s.full();
        let warn = full >= colonies::FULL;
        bar_row(&p, l, rt, y, "Storage", &format!("{}% full", (full * 100.0).round() as u32), if warn { MISSING_WARN } else { TEXT }, full as f32, if warn { MISSING_WARN } else { STORE_FILL });
        y += 36.0;
    }
    // opened: every facility
    if open {
        p.line_segment([pos2(l, y + 4.0), pos2(rt, y + 4.0)], Stroke::new(1.0, BORDER));
        y += 14.0;
        if s.facilities.is_empty() {
            p.text(pos2(l, y + 12.0), Align2::LEFT_CENTER, "No factories on this colony", font(12.0), MUTED);
        }
        for f in &s.facilities {
            lamp(&p, Rect::from_min_size(pos2(l, y + 5.0), Vec2::splat(LAMP)), f.kind, f.active);
            let kind = match f.kind {
                pi::Factory::Basic => "Basic facility",
                pi::Factory::Advanced => "Advanced facility",
                pi::Factory::HighTech => "High-tech plant",
            };
            let what = f.makes.map_or(format!("{kind} · no schematic"), |m| format!("{kind} · {}", pi.name(m)));
            let (st, stc) = if f.active { ("Active", MUTED) } else { ("Idle", ATTENTION) };
            p.text(pos2(rt, y + 12.0), Align2::RIGHT_CENTER, st, font(12.0), stc);
            p.text(pos2(l + 24.0, y + 12.0), Align2::LEFT_CENTER, elide(&p, &what, font(12.5), rt - l - 80.0), font(12.5), TEXT);
            y += 24.0;
        }
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(if open { "Click to close" } else { "Click to list every facility" })
}

/// A character's name over a thin rule, heading their colonies.
fn group_header(ui: &mut Ui, portrait: Option<&TextureHandle>, colour: Color32, name: &str, sub: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
    let p = ui.painter();
    character_face(p, pos2(r.left() + 20.0, r.center().y), 20.0, portrait, colour, name);
    let ng = p.layout_no_wrap(name.to_string(), font_bold(15.0), TEXT);
    let sg = p.layout_no_wrap(sub.to_string(), font(12.0), MUTED);
    let tw = ng.size().x.max(sg.size().x);
    p.galley(pos2(r.left() + 52.0, r.top() + 2.0), ng, TEXT);
    p.galley(pos2(r.left() + 52.0, r.top() + 21.0), sg, MUTED);
    let x = r.left() + 52.0 + tw + 16.0;
    if x < r.right() {
        p.line_segment([pos2(x, r.center().y), pos2(r.right(), r.center().y)], Stroke::new(1.0, BORDER));
    }
}

fn lamp_legend(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let p = ui.painter();
    p.line_segment([r.left_top(), r.right_top()], Stroke::new(1.0, BORDER));
    let mut x = r.left();
    for (kind, active, label) in [
        (pi::Factory::Basic, true, "Basic facility"),
        (pi::Factory::Advanced, true, "Advanced facility"),
        (pi::Factory::HighTech, true, "High-tech plant"),
        (pi::Factory::Basic, false, "Idle"),
    ] {
        lamp(p, Rect::from_min_size(pos2(x, r.top() + 12.0), Vec2::splat(LAMP)), kind, active);
        let g = p.layout_no_wrap(label.to_string(), font(12.0), MUTED);
        let gw = g.size().x;
        p.galley(pos2(x + LAMP + 7.0, r.top() + 19.0 - g.size().y / 2.0), g, MUTED);
        x += LAMP + 7.0 + gw + 22.0;
    }
}

// ----------------------------------------------------------------------------- Locations widgets
/// EVE's own security colours, one per shown step from 1.0 down to 0.0 (and below).
fn sec_colour(s: f32) -> Color32 {
    const STEPS: [(u8, u8, u8); 11] = [
        (0x8d, 0x32, 0x64), // 0.0 and below
        (0x72, 0x20, 0x20), // 0.1
        (0xbb, 0x11, 0x16), // 0.2
        (0xce, 0x44, 0x0f), // 0.3
        (0xdc, 0x6d, 0x07), // 0.4
        (0xf3, 0xfd, 0x82), // 0.5
        (0x71, 0xe5, 0x54), // 0.6
        (0x60, 0xdb, 0xa3), // 0.7
        (0x4e, 0xce, 0xf8), // 0.8
        (0x39, 0x9a, 0xeb), // 0.9
        (0x2c, 0x75, 0xe1), // 1.0
    ];
    let i = (map::shown_security(s) * 10.0).round().clamp(0.0, 10.0) as usize;
    let (r, g, b) = STEPS[i];
    Color32::from_rgb(r, g, b)
}

/// Wormhole systems' colour (no security to colour by).
const WSPACE: Color32 = Color32::from_rgb(0xa8, 0x8b, 0xe8);

/// A system's label colour: its security colour, or the wormhole colour.
fn sys_colour(s: &map::System) -> Color32 {
    if s.class.is_some() { WSPACE } else { sec_colour(s.security) }
}

fn band_colour(b: map::Band) -> Color32 {
    match b {
        map::Band::High => sec_colour(0.6),
        map::Band::Low => sec_colour(0.4),
        map::Band::Null => Color32::from_rgb(0xc0, 0x3a, 0x7e), // brighter than 0.0's own, to read on dark
        map::Band::Wormhole => WSPACE,
    }
}

/// The search suggestions, floating under the search box. Returns a clicked system.
fn suggestions(ui: &mut Ui, below: Rect, found: &[&map::System], hi: usize, query: &str, bands: &[map::Band]) -> Option<u32> {
    let mut pick = None;
    egui::Area::new(egui::Id::unique("pi_loc_suggestions")).order(egui::Order::Foreground).fixed_pos(below.left_bottom() + vec2(0.0, 4.0)).show(ui.ctx(), |ui| {
        egui::Frame::new().fill(Color32::from_rgb(0x1e, 0x1c, 0x1a)).stroke(Stroke::new(1.0, Color32::from_rgb(0x4a, 0x44, 0x3e))).show(ui, |ui| {
            let w = below.width().max(340.0);
            if found.is_empty() {
                let which = bands.iter().map(|b| b.label().to_lowercase()).collect::<Vec<_>>().join(" / ");
                let (r, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
                let msg = if which.is_empty() { "Turn on High, Low or Null to search".to_string() } else { format!("No {which} systems match \u{201c}{query}\u{201d}") };
                ui.painter().text(pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, msg, font(13.0), MUTED);
            }
            for (i, s) in found.iter().enumerate() {
                let (r, resp) = ui.allocate_exact_size(vec2(w, 40.0), Sense::click());
                let p = ui.painter();
                if i == hi || resp.hovered() {
                    p.rect_filled(r, 0.0, Color32::from_rgb(0x2a, 0x27, 0x25));
                }
                p.text(pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, s.label(), font_bold(13.0), sys_colour(s));
                p.text(pos2(r.left() + 80.0, r.center().y), Align2::LEFT_CENTER, &s.name, font(13.5), TEXT);
                p.text(pos2(r.right() - 12.0, r.center().y), Align2::RIGHT_CENTER, &s.region, font(12.0), MUTED);
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    pick = Some(s.id);
                }
            }
        });
    });
    pick
}

/// A small system chip: "★ Jita 0.9", "Aere 3 colonies", or a plain label chip.
fn sys_chip(ui: &mut Ui, star: bool, name: &str, sub: &str, on: bool) -> egui::Response {
    let ng = ui.painter().layout_no_wrap(name.to_string(), font(13.0), TEXT);
    let sg = ui.painter().layout_no_wrap(sub.to_string(), font(12.0), MUTED);
    let star_w = if star { 18.0 } else { 0.0 };
    let w = 24.0 + star_w + ng.size().x + if sub.is_empty() { 0.0 } else { sg.size().x + 7.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(w, 34.0), Sense::click());
    let p = ui.painter();
    shape_fill(p, r, 6.0, 6.0, if on { CHARCOAL } else { SLOT });
    let stroke = if on {
        Stroke::new(1.5, GOLD)
    } else if resp.hovered() {
        Stroke::new(1.0, GOLD_PALE)
    } else {
        Stroke::new(1.0, BORDER)
    };
    shape_stroke(p, r, 6.0, 6.0, stroke);
    let mut x = r.left() + 12.0;
    if star {
        p.text(pos2(x, r.center().y), Align2::LEFT_CENTER, "\u{2605}", font(13.0), GOLD);
        x += star_w;
    }
    let nw = ng.size().x;
    p.galley(pos2(x, r.center().y - ng.size().y / 2.0), ng, TEXT);
    if !sub.is_empty() {
        p.galley(pos2(x + nw + 7.0, r.center().y - sg.size().y / 2.0), sg, MUTED);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

fn pin_button(ui: &mut Ui, pinned: bool) -> egui::Response {
    let label = if pinned { "Pinned" } else { "Pin system" };
    let g = ui.painter().layout_no_wrap(label.to_string(), font_bold(13.0), TEXT);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 46.0, 36.0), Sense::click());
    let p = ui.painter();
    shape_fill(p, r, 6.0, 6.0, CHARCOAL);
    let stroke = if pinned {
        Stroke::new(1.5, GOLD)
    } else if resp.hovered() {
        Stroke::new(1.0, GOLD_PALE)
    } else {
        Stroke::new(1.0, Color32::from_rgb(0x4a, 0x44, 0x3e))
    };
    shape_stroke(p, r, 6.0, 6.0, stroke);
    p.text(pos2(r.left() + 16.0, r.center().y), Align2::CENTER_CENTER, if pinned { "\u{2605}" } else { "\u{2606}" }, font(15.0), GOLD);
    p.galley(pos2(r.left() + 30.0, r.center().y - g.size().y / 2.0), g, TEXT);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(if pinned { "Unpin: remove from Your systems" } else { "Keep this system in Your systems" })
}

/// Relative planet sizes on the orbit strip.
fn planet_size(kind: &str) -> f32 {
    match kind {
        "Gas" => 24.0,
        "Storm" => 19.0,
        "Temperate" | "Oceanic" => 15.0,
        "Ice" | "Plasma" => 13.0,
        "Lava" => 12.0,
        _ => 11.0,
    }
}

/// The sun on the left, a dashed orbit line, and each planet in order: sized by type, ringed when
/// the chosen plan needs its raws, a gold dot over your colonies.
fn orbit_strip(ui: &mut Ui, sys: &map::System, colonies: &HashSet<u64>, need: &[u32], lit: &dyn Fn(&str) -> bool) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 120.0), Sense::hover());
    let p = ui.painter_at(r);
    let cy = r.center().y - 6.0;
    let sun = pos2(r.left() + 40.0, cy);
    // a soft glow: many faint layers, then the bright core
    for i in 0..16 {
        let t = i as f32 / 15.0;
        p.circle_filled(sun, 46.0 - t * 30.0, Color32::from_rgba_unmultiplied(0xff, 0xae, 0x00, (6.0 + t * 14.0) as u8));
    }
    p.circle_filled(sun, 14.0, Color32::from_rgb(0xff, 0xd2, 0x7a));
    p.circle_filled(sun, 9.0, Color32::from_rgb(0xff, 0xf2, 0xd0));
    let line = [pos2(sun.x + 30.0, cy), pos2(r.right() - 20.0, cy)];
    p.extend(egui::Shape::dashed_line(&line, Stroke::new(1.0, BORDER), 4.0, 6.0));
    let n = sys.planets.len().max(1);
    let (x0, x1) = (r.left() + 150.0, r.right() - 50.0);
    let step = if n > 1 { ((x1 - x0) / (n - 1) as f32).min(150.0) } else { 0.0 };
    for (i, pl) in sys.planets.iter().enumerate() {
        let c = pos2(x0 + i as f32 * step, cy);
        let rad = planet_size(&pl.kind);
        let on = need.is_empty() || lit(&pl.kind);
        let fade = |col: Color32| if on { col } else { col.gamma_multiply(0.4) };
        if !need.is_empty() && on {
            p.circle_stroke(c, rad + 7.0, Stroke::new(1.0, GOLD_PALE.gamma_multiply(0.55)));
        }
        p.circle_filled(c, rad, fade(planet_colour(&pl.kind)));
        p.circle_filled(c + vec2(rad * 0.25, rad * 0.25), rad * 0.8, Color32::from_black_alpha(if on { 70 } else { 30 }));
        if colonies.contains(&(pl.id as u64)) {
            p.circle_filled(pos2(c.x, cy - rad - 12.0), 3.5, GOLD);
        }
        p.text(pos2(c.x, r.bottom() - 10.0), Align2::CENTER_CENTER, map::roman(pl.index), font(12.0), fade(MUTED));
    }
}

fn verdict_box(ui: &mut Ui, title: &str, sub: &str, ok: bool) {
    let w = ui.available_width().min(760.0);
    let (r, _) = ui.allocate_exact_size(vec2(w, 56.0), Sense::hover());
    let p = ui.painter();
    let (fill, c) = if ok { (Color32::from_rgb(0x1f, 0x2a, 0x1c), OK) } else { (Color32::from_rgb(0x2c, 0x1d, 0x19), ATTENTION) };
    shape_fill(p, r, 6.0, 6.0, fill);
    p.text(pos2(r.left() + 16.0, r.top() + 19.0), Align2::LEFT_CENTER, elide(p, title, font_bold(13.5), w - 32.0), font_bold(13.5), c);
    p.text(pos2(r.left() + 16.0, r.top() + 38.0), Align2::LEFT_CENTER, elide(p, sub, font(12.0), w - 32.0), font(12.0), MUTED);
}

const RAW_H: f32 = 24.0;
const RAW_GAP: f32 = 6.0;

/// Where each raw-material chip goes in a card `w` wide: (raw, rect offset from the chips' top-left).
fn raw_chips(p: &egui::Painter, pi: &PiData, raws: &[u32], w: f32) -> Vec<(u32, Rect)> {
    let max = w - 36.0;
    let (mut x, mut y) = (0.0, 0.0);
    let mut out = Vec::new();
    for r in raws {
        let cw = p.layout_no_wrap(pi.name(*r).to_string(), font(12.0), TEXT).size().x + 18.0;
        if x > 0.0 && x + cw > max {
            x = 0.0;
            y += RAW_H + RAW_GAP;
        }
        out.push((*r, Rect::from_min_size(pos2(x, y), vec2(cw, RAW_H))));
        x += cw + RAW_GAP;
    }
    out
}

fn planet_card_height(ui: &Ui, pi: &PiData, raws: &[u32], w: f32) -> f32 {
    let chips = raw_chips(ui.painter(), pi, raws, w);
    let rows = chips.last().map_or(RAW_H, |(_, r)| r.bottom());
    16.0 + 34.0 + 14.0 + rows + 16.0
}

#[allow(clippy::too_many_arguments)]
fn planet_card(ui: &mut Ui, pi: &PiData, name: &str, pl: &map::Planet, raws: &[u32], need: &[u32], yours: bool, lit: Option<bool>, size: Vec2) {
    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter_at(r.expand(2.0));
    let dim = lit == Some(false);
    let fade = |c: Color32| if dim { c.gamma_multiply(0.5) } else { c };
    shape_fill(&p, r, CUT, CUT, fade(CHARCOAL));
    let stroke = if lit == Some(true) { Stroke::new(1.6, GOLD_PALE) } else { Stroke::new(1.2, pale_gold_a(64)) };
    shape_stroke(&p, r, CUT, CUT, stroke);
    let (l, rt) = (r.left() + 18.0, r.right() - 18.0);
    let g = pos2(l + 17.0, r.top() + 33.0);
    p.circle_filled(g, 17.0, fade(planet_colour(&pl.kind)));
    p.circle_filled(g + vec2(4.0, 4.0), 13.0, Color32::from_black_alpha(60));
    p.circle_filled(g - vec2(5.0, 5.0), 5.0, Color32::from_white_alpha(if dim { 15 } else { 40 }));
    let mut name_right = rt;
    if yours {
        let tg = p.layout_no_wrap("Your colony".to_string(), font_bold(11.0), GOLD_PALE);
        let tr = Rect::from_min_size(pos2(rt - tg.size().x - 16.0, r.top() + 22.0), vec2(tg.size().x + 16.0, 22.0));
        p.rect_filled(tr, 11.0, Color32::from_rgb(0x1b, 0x19, 0x18));
        p.galley(tr.center() - tg.size() / 2.0, tg, fade(GOLD_PALE));
        name_right = tr.left() - 8.0;
    }
    p.text(pos2(l + 44.0, r.top() + 25.0), Align2::LEFT_CENTER, elide(&p, name, font_bold(14.0), name_right - l - 44.0), font_bold(14.0), fade(TEXT));
    p.text(pos2(l + 44.0, r.top() + 43.0), Align2::LEFT_CENTER, &pl.kind, font(11.5), fade(MUTED));
    let top = pos2(l, r.top() + 64.0);
    if raws.is_empty() {
        p.text(top + vec2(0.0, RAW_H / 2.0), Align2::LEFT_CENTER, "No raw materials for PI", font(12.0), fade(MUTED));
    }
    for (raw, cr) in raw_chips(&p, pi, raws, r.width()) {
        let cr = cr.translate(top.to_vec2());
        let needed = need.contains(&raw);
        if needed {
            p.rect(cr, 12.0, Color32::from_rgb(0x3a, 0x2f, 0x1a), Stroke::new(1.0, Color32::from_rgb(0x6b, 0x54, 0x20)), egui::StrokeKind::Inside);
        } else {
            p.rect_filled(cr, 12.0, Color32::from_rgb(0x1b, 0x19, 0x18));
        }
        let (f, c) = if needed { (font_bold(12.0), GOLD_PALE) } else { (font(12.0), MUTED) };
        p.text(cr.center(), Align2::CENTER_CENTER, pi.name(raw), f, fade(c));
    }
}

impl Tool for PiTool {
    fn id(&self) -> &'static str {
        "pi"
    }

    fn name(&self) -> &'static str {
        "Planetary Interaction"
    }

    fn tagline(&self) -> &'static str {
        "PI chains for each character, checked against their skills"
    }

    fn icon(&self) -> Icon {
        Icon::Planet
    }

    fn receive(&mut self, r: Request, from: Option<&'static str>, sh: &mut Shared) {
        if let Request::PlanWithPi { product, qty } = r {
            self.tab = Tab::Plans;
            let character = match self.sel {
                Some(Sel::Character(id)) => Some(id),
                None => sh.accounts.first().map(|a| a.character_id),
            };
            // a rate that makes the planner's quantity in about a week
            let rate = (qty as f64 / (PLAN_WITH_PI_DAYS * 24.0)).ceil().max(1.0) as u32;
            self.dialog = Dialog::PlanWithPi { product, qty, character, rate };
            self.back_to = from.filter(|f| *f != "pi");
        }
    }

    fn tick(&mut self, sh: &mut Shared) {
        self.icons.poll(&sh.ctx);
        // share which products our plans make, for the Industry Planner's "Producing now"
        let mut view = tetherworks_core::shared::PiPlansView::default();
        for (cid, plans) in &self.plans {
            for p in plans {
                view.by_product.entry(p.product).or_default().push((*cid, p.id, p.rate));
            }
        }
        if *sh.pi_plans != view {
            sh.pi_plans = std::sync::Arc::new(view);
        }
        // characters removed elsewhere: don't keep showing them
        if let Some(Sel::Character(id)) = self.sel
            && !sh.accounts.iter().any(|a| a.character_id == id)
        {
            self.select(None, sh);
        }
        if self.sel.is_none()
            && let Some(a) = sh.accounts.first()
        {
            let id = a.character_id;
            self.select(Some(Sel::Character(id)), sh);
        }
    }

    fn ui(&mut self, ui: &mut Ui, sh: &mut Shared) {
        let id = match self.sel {
            Some(Sel::Character(id)) => Some(id),
            _ => None,
        };
        // the plan being shown, worked out once per frame
        let plan = id.and_then(|c| self.char_plans(c).iter().find(|p| Some(p.id) == self.plan).cloned());
        let w = plan.as_ref().map(|p| work(&sh.pi, p, self.skills.ccu, self.heads, self.margin()));
        if let (true, Tab::Plans, Some(c), Some(w)) = (self.drawer, self.tab, id, w.as_ref()) {
            egui::Panel::right("pi_skill_check")
                .exact_size(370.0)
                .frame(egui::Frame::new().fill(Color32::from_rgb(0x1e, 0x1c, 0x1a)).inner_margin(egui::Margin::symmetric(18, 14)).stroke(Stroke::new(1.0, BORDER)))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| self.drawer(ui, sh, c, w));
                });
        }
        egui::CentralPanel::default_margins().frame(egui::Frame::new().fill(GROUND).inner_margin(egui::Margin { left: 16, right: 16, top: 6, bottom: 0 })).show(ui, |ui| {
            sh.update_banner(ui);
            self.header(ui, sh);
            if sh.pi.is_empty() {
                no_data(ui, sh);
                return;
            }
            if sh.accounts.is_empty() {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Log in a character to plan PI").font(font_bold(16.0)));
                    ui.label(RichText::new("Plans are made per character and checked against their skills.").color(MUTED));
                    ui.add_space(10.0);
                    if shaped_button(ui, "Log in with EVE", true, 32.0).clicked() {
                        sh.start_login();
                    }
                });
                return;
            }
            self.tabs(ui, sh);
            match (self.tab, id) {
                (Tab::Totals, _) => self.totals(ui, sh),
                (Tab::Colonies, _) => self.colonies(ui, sh),
                (Tab::Locations, _) => self.locations(ui, sh),
                (Tab::Plans, Some(c)) => {
                    self.characters(ui, sh);
                    self.plan_cards(ui, sh, c);
                    match w.as_ref() {
                        Some(w) if !w.chain.is_empty() => {
                            self.toolbar(ui, sh, c, w);
                            // what this character's colonies are doing for each stage
                            let act = colonies::activity(&sh.pi, sh.colonies.get(&c).map_or(&[][..], |v| v.as_slice()), now_secs());
                            self.canvas(ui, &sh.pi, w, &act, sh.test);
                        }
                        _ => {
                            ui.add_space(60.0);
                            ui.vertical_centered(|ui| {
                                ui.label(RichText::new("No PI plans for this character yet").font(font_bold(16.0)));
                                ui.label(RichText::new("Add a plan to choose a product; it's checked against this character's skills as you build it.").color(MUTED));
                            });
                        }
                    }
                }
                (Tab::Plans, None) => self.characters(ui, sh),
            }
        });
    }

    fn menu(&mut self, ui: &mut Ui, sh: &mut Shared) {
        let can_add = self.tab == Tab::Plans && matches!(self.sel, Some(Sel::Character(_))) && !sh.pi.is_empty();
        if ui.add_enabled(can_add, egui::Button::new("New plan…")).clicked() {
            self.dialog = Dialog::Product { search: String::new(), change: None, focus: true };
            ui.close();
        }
        if ui.add_enabled(self.tab == Tab::Plans && self.plan.is_some(), egui::Button::new("Skill check")).clicked() {
            self.drawer = !self.drawer;
            ui.close();
        }
    }

    fn summary(&self, sh: &Shared) -> Summary {
        let plans: usize = self.plans.values().map(Vec::len).sum();
        let chars = self.plans.values().filter(|v| !v.is_empty()).count();
        let _ = sh;
        Summary {
            dial: None,
            lines: vec![
                vec![(plans.to_string(), Tone::Bold), (if plans == 1 { " plan".into() } else { " plans".into() }, Tone::Muted)],
                vec![(chars.to_string(), Tone::Bold), (" characters running PI".into(), Tone::Muted)],
            ],
            feature: None,
        }
    }

    fn modal_open(&self) -> bool {
        !matches!(self.dialog, Dialog::None)
    }

    fn store_settings(&self, s: &mut Settings) {
        s.set("pi_heads", self.heads);
        s.set("pi_link_margin", self.link_margin);
        s.set("pi_tab", self.tab.key());
        s.set("pi_pinned_systems", &self.pinned);
        if let Some(id) = self.loc_system {
            s.set("pi_location", id);
        }
        if let Some(Sel::Character(id)) = self.sel {
            s.set("pi_character", id);
        }
    }

    fn settings_changed(&mut self) -> bool {
        std::mem::take(&mut self.settings_dirty)
    }

    fn save(&mut self) {
        self.save_plans();
    }

    fn apply_sync(&mut self, _r: &tetherworks_core::esi::SyncResult) -> Option<String> {
        None
    }

    fn dialogs(&mut self, ctx: &egui::Context, sh: &mut Shared) {
        match self.dialog {
            Dialog::None => {}
            Dialog::Product { .. } => self.product_dialog(ctx, sh),
            Dialog::PlanWithPi { .. } => self.plan_with_pi_dialog(ctx, sh),
            _ => self.other_dialogs(ctx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_round_trip() {
        let mut plans: Plans = BTreeMap::new();
        plans.insert(90000001, vec![Plan { id: 1, product: 9848, rate: 3, name: String::new() }]);
        let json = serde_json::to_string(&plans).unwrap();
        let back: Plans = serde_json::from_str(&json).unwrap();
        assert_eq!(back, plans);
        // older or hand-written files without a name still load
        let back: Plans = serde_json::from_str(r#"{"90000001":[{"id":1,"product":9848,"rate":3}]}"#).unwrap();
        assert_eq!(back[&90000001][0].name, "");
    }

    #[test]
    fn tabs_and_times() {
        for t in Tab::ALL {
            assert_eq!(Tab::from_key(t.key()), Some(t), "the saved tab comes back");
        }
        assert_eq!(Tab::from_key("fleet"), None, "unknown tabs fall back");
        assert_eq!(sec_colour(0.04), sec_colour(0.1), "colour follows the security EVE shows");
        assert_eq!(left_text(0), "Finished");
        assert_eq!(left_text(13 * 3600 + 59), "13h left");
        assert_eq!(left_text(2 * 86400 + 4 * 3600), "2d 4h left");
        assert_eq!(short_left(30), "1m");
        assert_eq!((ago(120), ago(3 * 3600), ago(50 * 3600)), ("just now".into(), "3h ago".into(), "2d ago".into()));
    }

    #[test]
    fn verdict_counts_other_plans() {
        let w = Worked { chain: vec![], planets: vec![], fits: vec![] };
        assert!(verdict(&w, 2, 3).0, "3 planets, can run 3");
        assert!(!verdict(&w, 1, 3).0, "can run 2");
        assert_eq!(initials("Solus Alt"), "SA");
    }
}
