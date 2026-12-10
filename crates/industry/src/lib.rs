//! Industry Planner: pick a blueprint (or a saved plan), then build out its worktree: click an input
//! to build it too, down to raw materials, set how many to make, and see everything to buy.

mod canvas;
mod mine;
pub mod plan;

use crate::canvas::JobInfo;
use crate::canvas::{Action, PiSlot, View};
use crate::plan::{BpChoice, BpKind, BpOption, Owned, Ownership, Plan, Shopping};
use eframe::egui::{self, Align, Align2, Color32, CursorIcon, Layout, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2, pos2, vec2};
use tetherworks_core::esi;
use tetherworks_core::tool::Feature;
use tetherworks_core::gamedata::Entry;
use tetherworks_core::icons::Icons;
use tetherworks_core::motifs::Motif;
use tetherworks_core::settings::Settings;
use tetherworks_core::shared::{Request, Shared};
use tetherworks_core::theme::*;
use tetherworks_core::tool::{Icon, Summary, Tone, Tool};
use tetherworks_core::widgets::*;
use std::collections::HashMap;
use std::path::PathBuf;

const PLANS_FILE: &str = "plans.json";
/// Most search results listed in the New plan dialog.
const MAX_RESULTS: usize = 200;

enum Screen {
    Selection,
    Tree,
}

/// The plan open in the worktree.
struct Open {
    plan: Plan,
    /// In the saved list (changes save automatically). A new plan isn't until "Save plan".
    saved: bool,
    /// The name is still the automatic "Product × qty", so it follows the quantity.
    auto_name: bool,
}

enum Dialog {
    None,
    NewPlan {
        search: String,
        focus: bool,
    },
    Rename {
        id: u64,
        name: String,
    },
    Delete {
        id: u64,
    },
    /// Leaving a new plan that was never saved; then go to the `Pending` destination.
    KeepDraft,
}

/// Where to go once an unsaved draft is dealt with.
#[derive(Clone, Copy)]
enum Go {
    Selection,
    /// Back to the tool that sent us here (`IndustryTool::back_to`).
    Back,
    Start(u32),
    Open(u64),
}

pub struct IndustryTool {
    dir: PathBuf,
    plans: Vec<Plan>,
    screen: Screen,
    open: Option<Open>,
    view: View,
    /// The stage whose pop-up is showing.
    selected: Option<String>,
    dialog: Dialog,
    icons: Icons,
    /// Worktree view type: slim cards in tight columns (true) or full cards (false). In settings.json.
    compact: bool,
    /// One stage per item, quantities added up across the plan. In settings.json.
    merge: bool,
    settings_dirty: bool,
    /// The tool that opened the current plan (e.g. "collection"): ‹ and mouse back return there.
    back_to: Option<&'static str>,
    /// Where to go after the Keep this plan? dialog.
    pending: Go,
    /// The saved plans changed since `Shared::plans` was last published.
    plans_dirty: std::cell::Cell<bool>,
    /// `Shared::rev` when `Shared::plans` was last published.
    published_rev: u64,
    /// Undo/redo per plan (by ID), for this session.
    histories: HashMap<u64, History>,
    /// The "Used in…" dropdown after the final product: where its box is, and the search text.
    used_in: Option<(Rect, String)>,
    /// The Buy / Build with PI pop-up: which PI item, and its tile on screen.
    pi_popup: Option<(u32, Rect)>,
    /// The front page shows "My blueprints" (else saved plans).
    mine_tab: bool,
    mine_filter: mine::Filter,
    /// Owned blueprints, grouped (rebuilt when the shared data changes).
    mine_all: Option<(MineKey, Vec<mine::Group>)>,
    /// `mine_all` after the filter (rebuilt when either changes).
    mine_view: Option<(MineKey, mine::Filter, Vec<mine::Group>)>,
    /// "Start a plan" from My blueprints: the exact blueprint to build the new plan with.
    start_with: Option<BpChoice>,
}

/// Identifies the shared data My blueprints was built from.
type MineKey = (u64, usize, usize, usize);

fn mine_key(sh: &Shared) -> MineKey {
    (sh.rev, std::sync::Arc::as_ptr(&sh.collection) as usize, std::sync::Arc::as_ptr(&sh.copies) as usize, std::sync::Arc::as_ptr(&sh.details) as usize)
}

/// The automatic plan name, "Product × qty".
fn auto_name(plan: &Plan, recipes: &tetherworks_core::recipes::Recipes) -> String {
    format!("{} × {}", recipes.name(plan.product_id), thousands(plan.qty))
}

/// The plan still has its automatic name (so it should follow the product and quantity).
fn has_auto_name(o: &Open, recipes: &tetherworks_core::recipes::Recipes) -> bool {
    o.auto_name || o.plan.name == auto_name(&o.plan, recipes)
}

/// Most undo steps kept per plan.
const HISTORY_MAX: usize = 100;

/// A plan's undo and redo steps (whole copies of the plan; they're small).
#[derive(Default)]
struct History {
    undo: Vec<Plan>,
    redo: Vec<Plan>,
    /// The plan as of the last recorded change.
    last: Option<Plan>,
    last_at: Option<std::time::Instant>,
    /// The last change only touched numbers or the name (so a quick follow-up joins the same step).
    last_minor: bool,
}

/// Same plan apart from when it was edited.
fn same_content(a: &Plan, b: &Plan) -> bool {
    let mut b = b.clone();
    b.edited = a.edited;
    *a == b
}

/// Only quantities, ME/TE or the name differ: typing and stepper clicks in a row count as one step.
fn minor_change(a: &Plan, b: &Plan) -> bool {
    a.product_id == b.product_id && a.expanded == b.expanded && a.as_input == b.as_input && a.bp == b.bp && a.pi_build == b.pi_build
}

fn now_unix() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// "today, 21:40", "yesterday", "3 days ago", "last week", or a date-ish fallback.
fn edited_ago(t: i64, now: i64) -> String {
    let days = (now - t).max(0) / 86_400;
    match days {
        0 => {
            let s = t.rem_euclid(86_400);
            format!("today, {:02}:{:02} EVE", s / 3600, s % 3600 / 60)
        }
        1 => "yesterday".into(),
        2..=6 => format!("{days} days ago"),
        7..=13 => "last week".into(),
        _ => format!("{} weeks ago", days / 7),
    }
}

impl IndustryTool {
    pub fn new(sh: &Shared) -> Self {
        let dir = sh.dir.clone();
        // An unreadable plans file is copied aside (and reported at start-up) rather than lost.
        let plans: Vec<Plan> = tetherworks_core::gamedata::load_or_set_aside(&dir.join(PLANS_FILE)).unwrap_or_default();
        let mut tool = Self {
            icons: Icons::new(dir.join("icons"), sh.ctx.clone()),
            dir,
            plans,
            screen: Screen::Selection,
            open: None,
            view: View::default(),
            selected: None,
            dialog: Dialog::None,
            compact: sh.settings.get::<String>("industry_view").is_some_and(|v| v == "compact"),
            merge: sh.settings.get("industry_merge").unwrap_or(false),
            settings_dirty: false,
            back_to: None,
            pending: Go::Selection,
            plans_dirty: std::cell::Cell::new(true),
            published_rev: 0,
            histories: HashMap::new(),
            used_in: None,
            pi_popup: None,
            mine_tab: false,
            mine_filter: mine::Filter::default(),
            mine_all: None,
            mine_view: None,
            start_with: None,
        };
        if sh.test {
            if let Ok(v) = std::env::var("BPO_TEST_VIEW") {
                tool.compact = v == "compact";
            }
            if std::env::var_os("BPO_TEST_MERGE").is_some() {
                tool.merge = true;
            }
        }
        // Screenshot runs: BPO_TEST_PLAN=<index> opens a saved plan, BPO_TEST_NEWPLAN shows the dialog.
        if sh.test {
            if let Some(i) = std::env::var("BPO_TEST_PLAN").ok().and_then(|v| v.parse::<usize>().ok())
                && let Some(p) = tool.plans.get(i).cloned()
            {
                tool.open_plan(p, true);
                // BPO_TEST_STAGE=<path> opens that stage's pop-up
                tool.selected = std::env::var("BPO_TEST_STAGE").ok();
                // BPO_TEST_PIPOP=<item> opens that PI input's Buy / Build pop-up
                if let Some(item) = std::env::var("BPO_TEST_PIPOP").ok().and_then(|v| v.parse::<u32>().ok()) {
                    tool.pi_popup = Some((item, Rect::from_min_size(pos2(520.0, 330.0), vec2(64.0, 64.0))));
                }
            }
            // BPO_TEST_MINE shows the My blueprints tab (BPO_TEST_SEARCH filters it, BPO_TEST_BUSY ticks Busy only)
            if std::env::var_os("BPO_TEST_MINE").is_some() {
                tool.mine_tab = true;
                tool.mine_filter.search = std::env::var("BPO_TEST_SEARCH").unwrap_or_default();
                tool.mine_filter.busy_only = std::env::var_os("BPO_TEST_BUSY").is_some();
            }
            if std::env::var_os("BPO_TEST_NEWPLAN").is_some() {
                tool.dialog = Dialog::NewPlan { search: std::env::var("BPO_TEST_SEARCH").unwrap_or_default(), focus: false };
            }
        }
        tool
    }

    fn save_plans(&self) {
        self.plans_dirty.set(true);
        if let Ok(json) = serde_json::to_vec_pretty(&self.plans) {
            let _ = tetherworks_core::gamedata::atomic_write(&self.dir.join(PLANS_FILE), &json);
        }
    }

    fn open_plan(&mut self, plan: Plan, saved: bool) {
        let h = self.histories.entry(plan.id).or_default();
        if h.last.is_none() {
            h.last = Some(plan.clone());
        }
        self.used_in = None;
        self.open = Some(Open { auto_name: false, plan, saved });
        self.screen = Screen::Tree;
        self.view = View::default();
        self.selected = None;
    }

    fn new_plan(&mut self, sh: &Shared, blueprint_id: u32) {
        let Some(r) = sh.recipes.for_blueprint(blueprint_id) else {
            return;
        };
        let qty = r.product_qty.max(1) as u64;
        let id = self.plans.iter().map(|p| p.id).max().unwrap_or(0).max(now_unix() as u64) + 1;
        let name = format!("{} × {}", sh.recipes.name(r.product_id), thousands(qty));
        let mut plan = Plan::new(id, r.product_id, name, qty, now_unix());
        // started from My blueprints: build with that exact original / copy
        if let Some(c) = self.start_with.take() {
            plan.bp.insert(r.product_id, c);
        }
        self.open_plan(plan, false);
        if let Some(o) = &mut self.open {
            o.auto_name = true;
        }
    }

    /// Record the open plan's change for undo, and store it (saved plans only).
    fn changed(&mut self) {
        self.record();
        self.store();
    }

    /// Add an undo step for the open plan's latest change (quick number/name edits join one step).
    fn record(&mut self) {
        let Some(o) = &self.open else { return };
        let h = self.histories.entry(o.plan.id).or_default();
        let Some(last) = h.last.take() else {
            h.last = Some(o.plan.clone());
            return;
        };
        if same_content(&last, &o.plan) {
            h.last = Some(last);
            return;
        }
        let minor = minor_change(&last, &o.plan);
        let recent = h.last_at.is_some_and(|t| t.elapsed().as_secs_f32() < 1.0);
        if !(minor && h.last_minor && recent) {
            h.undo.push(last);
            if h.undo.len() > HISTORY_MAX {
                h.undo.remove(0);
            }
        }
        h.redo.clear();
        h.last = Some(o.plan.clone());
        h.last_at = Some(std::time::Instant::now());
        h.last_minor = minor;
    }

    fn can_undo(&self, redo: bool) -> bool {
        self.open.as_ref().and_then(|o| self.histories.get(&o.plan.id)).is_some_and(|h| if redo { !h.redo.is_empty() } else { !h.undo.is_empty() })
    }

    /// Step the open plan back (or forward, `redo`) through its history.
    fn undo(&mut self, redo: bool) {
        let Some(o) = &mut self.open else { return };
        let h = self.histories.entry(o.plan.id).or_default();
        let (from, to) = if redo { (&mut h.redo, &mut h.undo) } else { (&mut h.undo, &mut h.redo) };
        let Some(prev) = from.pop() else { return };
        to.push(o.plan.clone());
        if prev.product_id != o.plan.product_id || prev.expanded != o.plan.expanded {
            self.view.fit = true;
        }
        o.plan = prev;
        h.last = Some(o.plan.clone());
        h.last_at = None;
        h.last_minor = false;
        self.selected = None;
        self.used_in = None;
        self.store();
    }

    /// Store the open plan (saved plans only).
    fn store(&mut self) {
        let Some(o) = &mut self.open else { return };
        o.plan.edited = now_unix();
        if o.saved {
            if let Some(p) = self.plans.iter_mut().find(|p| p.id == o.plan.id) {
                *p = o.plan.clone();
            }
            self.save_plans();
        }
    }

    fn save_open(&mut self) {
        let Some(o) = &mut self.open else { return };
        o.saved = true;
        o.plan.edited = now_unix();
        let plan = o.plan.clone();
        match self.plans.iter_mut().find(|p| p.id == plan.id) {
            Some(p) => *p = plan,
            None => self.plans.push(plan),
        }
        self.save_plans();
    }

    /// Leave the open plan for `to`, asking about an unsaved draft first.
    fn go(&mut self, to: Go, sh: &mut Shared) {
        let same = match (to, &self.open) {
            (Go::Open(id), Some(o)) => o.saved && o.plan.id == id,
            _ => false,
        };
        if same {
            self.screen = Screen::Tree;
            return;
        }
        if self.open.as_ref().is_some_and(|o| !o.saved) {
            self.pending = to;
            self.dialog = Dialog::KeepDraft;
            return;
        }
        self.arrive(to, sh);
    }

    /// Go to `to` now (any draft was saved or discarded).
    fn arrive(&mut self, to: Go, sh: &mut Shared) {
        self.screen = Screen::Selection;
        self.open = None;
        self.selected = None;
        match to {
            Go::Selection => self.back_to = None,
            Go::Back => {
                if let Some(id) = self.back_to.take() {
                    sh.requests.push(Request::OpenTool(id));
                }
            }
            Go::Start(bp) => self.new_plan(sh, bp),
            Go::Open(id) => {
                if let Some(p) = self.plans.iter().find(|p| p.id == id).cloned() {
                    self.open_plan(p, true);
                }
            }
        }
    }

    /// ‹ in the worktree (and mouse back): to the tool that sent us here, else plan selection.
    fn leave_tree(&mut self, sh: &mut Shared) {
        self.go(if self.back_to.is_some() { Go::Back } else { Go::Selection }, sh);
    }

    fn back_label(&self) -> &'static str {
        match self.back_to {
            Some("collection") => "‹ Blueprint Collection",
            Some(_) => "‹ Back",
            None => "‹ Plan selection",
        }
    }

    // ------------------------------------------------------------------ my blueprints
    /// Owned blueprints, grouped; rebuilt only when the shared data changes.
    fn mine_groups(&mut self, sh: &Shared) -> &[mine::Group] {
        let key = mine_key(sh);
        if self.mine_all.as_ref().is_none_or(|(k, _)| *k != key) {
            let all = mine::groups(&sh.recipes, &ownership(sh), &sh.entries);
            self.mine_all = Some((key, all));
        }
        &self.mine_all.as_ref().expect("built").1
    }

    /// The "My blueprints" tab: filters, then one card per blueprint with a row per original /
    /// copy group. Only the cards on screen are drawn (lists can run to thousands of copies).
    fn my_blueprints(&mut self, ui: &mut Ui, sh: &mut Shared) {
        let key = mine_key(sh);
        let total: usize = self.mine_groups(sh).iter().map(|g| g.rows.len()).sum();
        let chars = mine::characters(self.mine_groups(sh));
        // filters
        let f = &mut self.mine_filter;
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut f.search).hint_text("Search name or group: ships, mining, frigate…").desired_width(300.0));
            ui.add_space(6.0);
            for (label, kind) in [("All", None), ("Originals", Some(BpKind::Bpo)), ("Copies", Some(BpKind::Bpc))] {
                if shaped_button(ui, label, f.kind == kind, 26.0).clicked() {
                    f.kind = kind;
                }
            }
            ui.add_space(6.0);
            egui::ComboBox::from_id_salt("mine_char").width(150.0).selected_text(f.character.clone().unwrap_or_else(|| "All characters".into())).show_ui(
                ui,
                |ui| {
                    ui.selectable_value(&mut f.character, None, "All characters");
                    for c in &chars {
                        ui.selectable_value(&mut f.character, Some(c.clone()), c);
                    }
                },
            );
            ui.checkbox(&mut f.busy_only, "Busy only");
            let sort_label = match f.sort {
                mine::Sort::Name => "Sort: Name",
                mine::Sort::Research => "Sort: Best ME/TE",
                mine::Sort::Runs => "Sort: Runs left",
            };
            egui::ComboBox::from_id_salt("mine_sort").width(140.0).selected_text(sort_label).show_ui(ui, |ui| {
                ui.selectable_value(&mut f.sort, mine::Sort::Name, "Name");
                ui.selectable_value(&mut f.sort, mine::Sort::Research, "Best ME/TE");
                ui.selectable_value(&mut f.sort, mine::Sort::Runs, "Runs left");
            });
        });
        // filtered view, rebuilt when the data or the filter changes
        let now = esi::now_unix();
        if self.mine_view.as_ref().is_none_or(|(k, fl, _)| *k != key || fl != &self.mine_filter) {
            let jobs = &sh.jobs;
            let view = mine::filtered(&self.mine_all.as_ref().expect("built").1, &self.mine_filter, |bp, r| {
                running_job(jobs, bp, &r.character, r.kind == BpKind::Bpo, now).is_some()
            });
            self.mine_view = Some((key, self.mine_filter.clone(), view));
        }
        let view = &self.mine_view.as_ref().expect("built").2;
        let shown: usize = view.iter().map(|g| g.rows.len()).sum();
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!("{} of {} blueprints (originals and copy groups)", thousands(shown as u64), thousands(total as u64)))
                .color(MUTED)
                .font(font(12.0)),
        );
        ui.add_space(6.0);
        if total == 0 {
            ui.add_space(20.0);
            ui.label(RichText::new("No blueprints yet. Log in with EVE on the hub to sync yours, or tick originals in Blueprint Collection.").color(MUTED));
            return;
        }
        if view.is_empty() {
            ui.add_space(20.0);
            ui.label(RichText::new("No blueprints match. Clear the search or filters.").color(MUTED));
            return;
        }
        const HEAD: f32 = 58.0;
        const ROW: f32 = 34.0;
        const GAP: f32 = 8.0;
        let heights: Vec<f32> = view.iter().map(|g| HEAD + ROW * g.rows.len() as f32).collect();
        let total_h: f32 = heights.iter().sum::<f32>() + GAP * heights.len() as f32;
        let mut start: Option<(u32, BpChoice)> = None;
        let mut open: Option<u64> = None;
        let mut animating = false;
        let plans = sh.plans.clone();
        egui::ScrollArea::vertical().auto_shrink(false).show_viewport(ui, |ui, vp| {
            let w = ui.available_width() - 8.0;
            let (area, _) = ui.allocate_exact_size(vec2(w, total_h), Sense::hover());
            let mut y = 0.0;
            for (g, h) in view.iter().zip(&heights) {
                let card = Rect::from_min_size(area.min + vec2(0.0, y), vec2(w, *h));
                y += h + GAP;
                if card.bottom() < area.top() + vp.top() || card.top() > area.top() + vp.bottom() {
                    continue;
                }
                let p = ui.painter();
                shape(p, card, 10.0, CUT, CHARCOAL, Stroke::new(1.0, BORDER));
                // header: icon, name, what it makes, counts, plans
                let ir = Rect::from_min_size(card.min + vec2(14.0, 11.0), Vec2::splat(36.0));
                plan_icon(p, ir, g.product, sh, &mut self.icons);
                let p = ui.painter();
                let pr = Rect::from_min_size(pos2(card.right() - 14.0 - 110.0, card.top() + 16.0), vec2(110.0, 24.0));
                let list = plans.by_blueprint.get(&g.blueprint).filter(|l| !l.is_empty());
                let o = g.rows.iter().filter(|r| r.kind == BpKind::Bpo).count();
                let c = g.rows.len() - o;
                let sum = [(o > 0).then(|| format!("{o} BPO")), (c > 0).then(|| format!("{c} BPC"))].into_iter().flatten().collect::<Vec<_>>().join(" · ");
                let sg = p.layout_no_wrap(sum, font(12.0), MUTED);
                let sx = pr.left() - 12.0 - sg.size().x;
                p.galley(pos2(sx, pr.center().y - sg.size().y / 2.0), sg, MUTED);
                let tx = ir.right() + 12.0;
                let tw = sx - 12.0 - tx;
                p.text(pos2(tx, card.top() + 21.0), Align2::LEFT_CENTER, elide(p, &g.name, font_bold(14.0), tw), font_bold(14.0), TEXT);
                p.text(
                    pos2(tx, card.top() + 39.0),
                    Align2::LEFT_CENTER,
                    elide(
                        p,
                        &if g.item_group.is_empty() { format!("Makes {}", g.product_name) } else { format!("Makes {} · {}", g.product_name, g.item_group) },
                        font(12.0),
                        tw,
                    ),
                    font(12.0),
                    MUTED,
                );
                let presp = ui.interact(pr, ui.scope_id().with(("mine_plans", g.blueprint)), if list.is_some() { Sense::click() } else { Sense::hover() });
                let p = ui.painter();
                let n = list.map_or(0, |l| l.len());
                let (label, col) =
                    if n == 0 { ("In no plans".to_string(), MUTED) } else { (format!("In {n} plan{}", if n == 1 { "" } else { "s" }), GOLD_PALE) };
                p.rect_stroke(pr, 3.0, Stroke::new(1.0, if presp.hovered() && n > 0 { GOLD_PALE } else { SLOT_BORDER }), egui::StrokeKind::Inside);
                if n > 0 {
                    p.text(pr.center() - vec2(6.0, 0.0), Align2::CENTER_CENTER, label, font(12.0), col);
                    let c = pos2(pr.right() - 12.0, pr.center().y);
                    p.add(egui::Shape::convex_polygon(vec![c + vec2(-4.0, -2.0), c + vec2(4.0, -2.0), c + vec2(0.0, 3.0)], col, Stroke::NONE));
                } else {
                    p.text(pr.center(), Align2::CENTER_CENTER, label, font(12.0), col);
                }
                if let Some(list) = list {
                    let presp = presp.on_hover_cursor(CursorIcon::PointingHand);
                    egui::Popup::from_toggle_button_response(&presp).show(|ui| {
                        ui.set_min_width(260.0);
                        for r in list {
                            let tag = if r.final_product { "Final" } else { "Stage" };
                            if ui.selectable_label(false, format!("{tag} · {}", r.name)).clicked() {
                                open = Some(r.id);
                            }
                        }
                    });
                }
                // rows
                for (k, r) in g.rows.iter().enumerate() {
                    let rr = Rect::from_min_size(pos2(card.left() + 1.0, card.top() + HEAD + ROW * k as f32), vec2(card.width() - 2.0, ROW));
                    if rr.bottom() < area.top() + vp.top() || rr.top() > area.top() + vp.bottom() {
                        continue;
                    }
                    let job = running_job(&sh.jobs, g.blueprint, &r.character, r.kind == BpKind::Bpo, now);
                    let p = ui.painter();
                    p.hline(rr.x_range(), rr.top(), Stroke::new(1.0, Color32::from_rgb(0x2a, 0x27, 0x25)));
                    if let Some(j) = job {
                        let clip = p.with_clip_rect(rr.intersect(p.clip_rect()));
                        let t = if animations() && !sh.test { ui.input(|i| i.time) as f32 } else { 0.0 };
                        // Just left of the Start a plan button (13 px margin, 96 px wide); Unan picked radius 44, centre 6 px inside the button's edge.
                        let centre = pos2(rr.right() - 13.0 - 96.0 + 6.0, rr.center().y);
                        tetherworks_core::motifs::paint_motif_at(&clip, rr, centre, 44.0, (0.0, 0.0), job_motif(j.activity), t);
                        animating |= animations() && !sh.test;
                    }
                    let cy = rr.center().y;
                    let (tag, tc, tb) = match r.kind {
                        BpKind::Bpo => ("BPO", GOLD, Color32::from_rgb(0xa3, 0x70, 0x00)),
                        BpKind::Bpc => ("BPC", GOLD_PALE, Color32::from_rgb(0x8a, 0x7a, 0x55)),
                    };
                    let tr = Rect::from_min_size(pos2(rr.left() + 13.0, cy - 8.0), vec2(38.0, 16.0));
                    p.rect_stroke(tr, 0.0, Stroke::new(1.0, tb), egui::StrokeKind::Inside);
                    p.text(tr.center(), Align2::CENTER_CENTER, tag, font_bold(10.5), tc);
                    p.text(
                        pos2(tr.right() + 14.0, cy),
                        Align2::LEFT_CENTER,
                        format!("{} / {}", r.me, r.te),
                        font_bold(12.0),
                        Color32::from_rgb(0x7f, 0xb2, 0xe5),
                    );
                    let who_x = tr.right() + 70.0;
                    p.text(pos2(who_x, cy), Align2::LEFT_CENTER, elide(p, &r.character, font(12.5), 120.0), font(12.5), TEXT);
                    let runs_x = who_x + 132.0;
                    let runs = match r.runs {
                        Some(n) => format!("{} runs left", thousands(n)),
                        None => "—".into(),
                    };
                    p.text(pos2(runs_x, cy), Align2::LEFT_CENTER, elide(p, &runs, font(12.0), 170.0), font(12.0), MUTED);
                    let br = Rect::from_min_size(pos2(rr.right() - 13.0 - 96.0, cy - 12.0), vec2(96.0, 24.0));
                    if let Some(j) = job {
                        let line = format!("{} · {} left", j.activity.label(), esi::format_remaining(j.end - now));
                        let jx = runs_x + 182.0;
                        p.text(pos2(jx, cy), Align2::LEFT_CENTER, elide(p, &line, font(12.0), (br.left() - 12.0 - jx).max(0.0)), font(12.0), GOLD_PALE);
                    }
                    let bresp = ui.interact(br, ui.scope_id().with(("mine_start", g.blueprint, k)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                    let p = ui.painter();
                    shape(
                        p,
                        br,
                        4.0,
                        5.0,
                        Color32::from_rgb(0x2b, 0x28, 0x26),
                        Stroke::new(1.0, if bresp.hovered() { GOLD_PALE } else { Color32::from_rgb(0x4a, 0x44, 0x3e) }),
                    );
                    p.text(br.center(), Align2::CENTER_CENTER, "Start a plan", font_bold(12.0), if bresp.hovered() { GOLD_PALE } else { TEXT });
                    if bresp.on_hover_text("New plan built with this exact blueprint").clicked() {
                        start = Some((g.blueprint, r.choice()));
                    }
                }
            }
        });
        if animating {
            ui.ctx().request_repaint();
        }
        if let Some((bp, choice)) = start {
            self.start_with = Some(choice);
            self.go(Go::Start(bp), sh);
        }
        if let Some(id) = open {
            self.go(Go::Open(id), sh);
        }
    }

    // ------------------------------------------------------------------ plan selection
    fn selection(&mut self, ui: &mut Ui, sh: &mut Shared) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if home_button(ui).on_hover_text("Back to the hub (Ctrl+H)").clicked() {
                sh.requests.push(Request::Home);
            }
            ui.label(RichText::new("›").font(font_bold(22.0)).color(MUTED));
            ui.label(RichText::new("Industry Planner").font(font_bold(26.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(8.0);
                let ready = !sh.recipes.is_empty();
                if ui.add_enabled_ui(ready, |ui| shaped_button(ui, "+ New plan", true, 32.0)).inner.clicked() {
                    self.dialog = Dialog::NewPlan { search: String::new(), focus: true };
                }
            });
        });
        ui.add_space(10.0);
        if sh.recipes.is_empty() {
            needs_game_data(ui, sh);
            ui.add_space(12.0);
        }
        // Saved plans | My blueprints
        let mine_count = self.mine_groups(sh).iter().map(|g| g.rows.len()).sum::<usize>();
        ui.horizontal(|ui| {
            if shaped_button(ui, &format!("Saved plans  {}", self.plans.len()), !self.mine_tab, 30.0).clicked() {
                self.mine_tab = false;
            }
            if shaped_button(ui, &format!("My blueprints  {}", thousands(mine_count as u64)), self.mine_tab, 30.0).clicked() {
                self.mine_tab = true;
            }
        });
        ui.add_space(10.0);
        if self.mine_tab {
            self.my_blueprints(ui, sh);
            return;
        }
        if self.plans.is_empty() {
            ui.add_space(20.0);
            ui.label(RichText::new("No plans yet. Use + New plan to pick a blueprint and build out its chain.").color(MUTED));
            return;
        }
        let mut plans = self.plans.clone();
        plans.sort_by_key(|p| std::cmp::Reverse(p.edited));
        let now = now_unix();
        let mut open = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let avail = ui.available_width() - 8.0;
            let gap = 12.0;
            let w = (avail - gap) / 2.0;
            let h = 84.0;
            let rows = plans.len().div_ceil(2);
            let (area, _) = ui.allocate_exact_size(vec2(avail, rows as f32 * (h + gap)), Sense::hover());
            for (i, p) in plans.iter().enumerate() {
                let r = Rect::from_min_size(area.min + vec2((i % 2) as f32 * (w + gap), (i / 2) as f32 * (h + gap)), vec2(w, h));
                let resp = ui.interact(r, ui.scope_id().with(("plan", p.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                // the two links on the right
                let painter = ui.painter();
                let del_g = painter.layout_no_wrap("Delete".into(), font(12.0), MUTED);
                let ren_g = painter.layout_no_wrap("Rename".into(), font(12.0), MUTED);
                let del_r = Rect::from_min_size(pos2(r.right() - 16.0 - del_g.size().x, r.center().y - 8.0), vec2(del_g.size().x, 16.0));
                let ren_r = Rect::from_min_size(pos2(del_r.left() - 12.0 - ren_g.size().x, del_r.top()), vec2(ren_g.size().x, 16.0));
                let del = ui.interact(del_r, ui.scope_id().with(("del", p.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                let ren = ui.interact(ren_r, ui.scope_id().with(("ren", p.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                let painter = ui.painter();
                let border = if resp.hovered() && !del.hovered() && !ren.hovered() { GOLD_PALE } else { BORDER };
                shape(painter, r, 10.0, CUT, CHARCOAL, Stroke::new(1.2, border));
                let ir = Rect::from_min_size(pos2(r.left() + 16.0, r.center().y - 22.0), Vec2::splat(44.0));
                plan_icon(painter, ir, p.product_id, sh, &mut self.icons);
                let tx = ir.right() + 14.0;
                let tw = ren_r.left() - 12.0 - tx;
                painter.text(pos2(tx, r.top() + 22.0), Align2::LEFT_CENTER, elide(painter, &p.name, font_bold(14.0), tw), font_bold(14.0), TEXT);
                let what = format!("{} · Make {}", sh.recipes.name(p.product_id), thousands(p.qty));
                painter.text(pos2(tx, r.top() + 41.0), Align2::LEFT_CENTER, elide(painter, &what, font_bold(12.0), tw), font_bold(12.0), GOLD_PALE);
                let stages = p.built_stages();
                let meta = format!("Edited {} · {} stage{} built", edited_ago(p.edited, now), stages + 1, if stages == 0 { "" } else { "s" });
                painter.text(pos2(tx, r.top() + 60.0), Align2::LEFT_CENTER, elide(painter, &meta, font(12.0), tw), font(12.0), MUTED);
                let c = |hov: bool| if hov { TEXT } else { MUTED };
                painter.text(ren_r.left_center(), Align2::LEFT_CENTER, "Rename", font(12.0), c(ren.hovered()));
                painter.text(del_r.left_center(), Align2::LEFT_CENTER, "Delete", font(12.0), c(del.hovered()));
                if ren.clicked() {
                    self.dialog = Dialog::Rename { id: p.id, name: p.name.clone() };
                } else if del.clicked() {
                    self.dialog = Dialog::Delete { id: p.id };
                } else if resp.clicked() {
                    open = Some(p.clone());
                }
            }
        });
        if let Some(p) = open {
            self.open_plan(p, true);
        }
    }

    // ------------------------------------------------------------------ worktree
    fn worktree(&mut self, ui: &mut Ui, sh: &mut Shared) {
        let Some(o) = &self.open else { return };
        let graph = {
            let own = ownership(sh);
            plan::graph(&o.plan, &sh.recipes, &own, self.merge)
        };
        let Some(graph) = graph else {
            ui.add_space(40.0);
            ui.label(RichText::new("This plan's product can't be built with the current game data.").color(MUTED));
            if shaped_button(ui, self.back_label(), false, 30.0).clicked() {
                self.leave_tree(sh);
            }
            return;
        };
        let pi_build = self.open.as_ref().map(|o| o.plan.pi_build.clone()).unwrap_or_default();
        let full = plan::shopping(&graph);
        let pi_slots = pi_slots(sh, &full, &pi_build);
        let shopping = full.split_pi(&pi_build);
        let root = &graph.nodes[0].node;
        let mut pi_act: Option<PiAct> = None;

        egui::Panel::right("shopping")
            .exact_size(290.0)
            .frame(egui::Frame::new().fill(CHARCOAL).inner_margin(egui::Margin::symmetric(14, 10)).stroke(Stroke::new(1.0, BORDER)))
            .show(ui, |ui| {
                // A solid scroll bar takes its own strip, so it never covers the quantities.
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if let Some(a) = shopping_list(ui, &shopping, root, sh, &mut self.icons, &pi_slots) {
                        pi_act = Some(a);
                    }
                });
            });

        let mut changed = false;
        let mut back = false;
        let mut save = false;
        let mut undo: Option<bool> = None;
        // what the final product can be used in, for the "Used in…" box
        let users = plan::users_of(&self.open.as_ref().expect("open plan").plan, &sh.recipes);
        // Fit after the tree is rebuilt next frame, so the new shape is what gets fitted.
        let mut refit = false;
        egui::CentralPanel::default_margins().frame(egui::Frame::new().fill(GROUND).inner_margin(egui::Margin { left: 16, right: 8, top: 6, bottom: 0 })).show(
            ui,
            |ui| {
                sh.update_banner(ui);
                let back_label = self.back_label();
                let (can_undo, can_redo) = (self.can_undo(false), self.can_undo(true));
                let o = self.open.as_mut().expect("open plan");
                ui.horizontal(|ui| {
                    if shaped_button(ui, back_label, false, 30.0).clicked() {
                        back = true;
                    }
                    ui.add_space(6.0);
                    let name = ui.add(
                        egui::TextEdit::singleline(&mut o.plan.name).font(font_bold(20.0)).frame(egui::Frame::NONE).desired_width(320.0).hint_text("Plan name"),
                    );
                    if name.changed() {
                        o.auto_name = false;
                        changed = true;
                    }
                    ui.add_space(8.0);
                    if ui.add_enabled_ui(can_undo, |ui| shaped_button(ui, "↩ Undo", false, 30.0)).inner.on_hover_text("Undo (Ctrl+Z)").clicked() {
                        undo = Some(false);
                    }
                    if ui.add_enabled_ui(can_redo, |ui| shaped_button(ui, "Redo ↪", false, 30.0)).inner.on_hover_text("Redo (Ctrl+Y)").clicked() {
                        undo = Some(true);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if o.saved {
                            ui.label(RichText::new("Saved automatically").color(MUTED).font(font(12.0)));
                        } else if shaped_button(ui, "Save plan", true, 30.0).clicked() {
                            save = true;
                        }
                        if shaped_button(ui, "Collapse all", false, 30.0).clicked() {
                            o.plan.collapse_all();
                            refit = true;
                            self.selected = None;
                            changed = true;
                        }
                        if shaped_button(ui, "Expand all", false, 30.0).clicked() {
                            o.plan.expand_all(&sh.recipes);
                            refit = true;
                            changed = true;
                        }
                        let mut qty = o.plan.qty;
                        let r = ui.add(egui::DragValue::new(&mut qty).range(1..=1_000_000_000u64).speed(1.0).custom_formatter(|v, _| thousands(v as u64)));
                        if r.changed() && qty != o.plan.qty {
                            let rename = has_auto_name(o, &sh.recipes);
                            o.plan.qty = qty.max(1);
                            if rename {
                                o.plan.name = auto_name(&o.plan, &sh.recipes);
                            }
                            changed = true;
                        }
                        ui.label(RichText::new("Quantity to make").color(MUTED).font(font(12.0)));
                    });
                });
                // view type and merging, on their own row so long plan names keep their room
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("View").color(MUTED).font(font(12.0)));
                    for (label, compact, tip) in
                        [("Detailed", false, "Full cards with every figure"), ("Compact", true, "Slim cards in tight columns: fits big chains on screen")]
                    {
                        if shaped_button(ui, label, self.compact == compact, 26.0).on_hover_text(tip).clicked() && self.compact != compact {
                            self.compact = compact;
                            self.settings_dirty = true;
                            refit = true;
                        }
                    }
                    ui.add_space(10.0);
                    if shaped_button(ui, "Merge duplicates", self.merge, 26.0)
                        .on_hover_text("Show each item once, with the amounts needed across the whole plan added up")
                        .clicked()
                    {
                        self.merge = !self.merge;
                        self.settings_dirty = true;
                        self.selected = None;
                        refit = true;
                    }
                });
                ui.add_space(4.0);
                let jobs = jobs_by_blueprint(&sh.jobs, esi::now_unix());
                let (action, selected_rect) = canvas::show(
                    ui,
                    &graph,
                    self.compact,
                    &sh.recipes,
                    &mut self.icons,
                    &mut self.view,
                    self.selected.as_deref(),
                    &jobs,
                    sh.test,
                    !users.is_empty(),
                    self.used_in.is_some(),
                    &pi_slots,
                );
                match action {
                    Some(Action::Expand(path)) => {
                        // merged inputs stand for the item everywhere it's bought
                        match path.strip_prefix('#').and_then(|t| t.parse::<u32>().ok()) {
                            Some(item) => {
                                let own = ownership(sh);
                                o.plan.expand_item(item, &sh.recipes, &own)
                            }
                            None => o.plan.expand(&path),
                        }
                        changed = true;
                    }
                    Some(Action::Select(path)) => {
                        self.selected = Some(path);
                        self.pi_popup = None;
                    }
                    Some(Action::PiInput(item, r)) => {
                        self.selected = None;
                        self.used_in = None;
                        self.pi_popup = if self.pi_popup.is_some_and(|(i, _)| i == item) { None } else { Some((item, r)) };
                    }
                    Some(Action::Deselect) => {
                        self.selected = None;
                        self.pi_popup = None;
                        self.used_in = None;
                    }
                    Some(Action::UsedIn(r)) => {
                        self.selected = None;
                        self.used_in = if self.used_in.is_some() { None } else { Some((r, String::new())) };
                    }
                    None => {}
                }
                // hint along the bottom
                let r = ui.available_rect_before_wrap();
                ui.painter().text(
                    pos2(r.left() + 4.0, r.bottom() - 12.0),
                    Align2::LEFT_CENTER,
                    "Drag to pan · scroll to zoom · click a + input to build it · click a stage for ME/TE and \"As Input\"",
                    font(11.5),
                    MUTED,
                );
                let fit_r = Rect::from_min_size(pos2(r.right() - 52.0, r.bottom() - 36.0), vec2(44.0, 28.0));
                if ui.put(fit_r, egui::Button::new("Fit")).on_hover_text("Fit the whole tree in view").clicked() {
                    self.view.fit = true;
                }
                if let Some((at, search)) = &mut self.used_in {
                    match used_in_popup(ui.ctx(), *at, search, &users, o.plan.product_id, sh, &mut self.icons) {
                        Some(Some((product, per_run))) => {
                            let qty = plan::qty_to_use_up(o.plan.qty, per_run, &sh.recipes, product);
                            let rename = has_auto_name(o, &sh.recipes);
                            o.plan.extend_up(product, qty);
                            if rename {
                                o.plan.name = auto_name(&o.plan, &sh.recipes);
                            }
                            self.used_in = None;
                            refit = true;
                            changed = true;
                        }
                        Some(None) => self.used_in = None,
                        None => {}
                    }
                }
                if let Some(path) = self.selected.clone()
                    && let Some(nr) = selected_rect
                {
                    changed |= self.stage_popup(ui, sh, &graph, &path, nr);
                }
                if let Some((item, at)) = self.pi_popup {
                    let qty = shopping.items.iter().find(|i| i.0 == item).map(|i| i.1).or(shopping.pi.iter().find(|i| i.0 == item).map(|i| i.1)).unwrap_or(0);
                    let slot = pi_slots.get(&item).cloned().unwrap_or_default();
                    if let Some(a) = pi_popup(ui.ctx(), at, item, qty, &slot, sh) {
                        pi_act = Some(a);
                    }
                }
            },
        );
        // Buy / Build with PI, from the pop-up or the side panel
        match pi_act {
            Some(PiAct::Build(item)) | Some(PiAct::Buy(item)) => {
                if let Some(o) = self.open.as_mut() {
                    if matches!(pi_act, Some(PiAct::Build(_))) {
                        o.plan.pi_build.insert(item);
                    } else {
                        o.plan.pi_build.remove(&item);
                    }
                    changed = true;
                }
            }
            Some(PiAct::Plan(product, qty)) => {
                self.pi_popup = None;
                sh.requests.push(Request::PlanWithPi { product, qty });
            }
            Some(PiAct::Close) => self.pi_popup = None,
            None => {}
        }
        if refit {
            self.view.fit = true;
        }
        if save {
            self.save_open();
        }
        if changed {
            self.changed();
        }
        if back {
            self.leave_tree(sh);
        }
        if let Some(redo) = undo {
            self.undo(redo);
        }
    }

    /// The pop-up beside a clicked stage: its figures, ME/TE, and "As Input". Returns true if the plan changed.
    fn stage_popup(&mut self, ui: &mut Ui, sh: &Shared, graph: &plan::Graph, path: &str, at: Rect) -> bool {
        let Some(node) = graph.nodes.iter().map(|g| &g.node).find(|n| n.path == path) else {
            self.selected = None;
            return false;
        };
        let is_root = node.path == graph.nodes[0].node.path;
        let name = sh.recipes.name(node.product).to_string();
        let reaction = node.recipe.activity == tetherworks_core::recipes::Activity::Reaction;
        let screen = ui.ctx().content_rect();
        let mut pos = pos2(at.right() + 10.0, at.top());
        if pos.x + 330.0 > screen.right() {
            pos.x = at.left() - 340.0;
        }
        let mut changed = false;
        let mut close = false;
        let mut refit = false;
        let o = self.open.as_mut().expect("open plan");
        egui::Area::new(egui::Id::unique("stage_popup")).order(egui::Order::Foreground).fixed_pos(pos).constrain(true).show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).inner_margin(12).show(ui, |ui| {
                ui.set_width(306.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&name).font(font_bold(14.0)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("×").on_hover_text("Close").clicked() {
                            close = true;
                        }
                    });
                });
                ui.add_space(4.0);
                egui::Grid::new("stage_figures").num_columns(2).spacing([10.0, 3.0]).min_col_width(110.0).show(ui, |ui| {
                    let mut row = |k: &str, v: String, c: Color32| {
                        ui.label(RichText::new(k).color(MUTED).font(font(12.0)));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(v).color(c).font(font_bold(12.0))));
                        ui.end_row();
                    };
                    row(if is_root { "Making" } else { "Needed" }, thousands(node.need), GOLD_PALE);
                    let per = node.recipe.product_qty.max(1);
                    row("Runs", if per > 1 { format!("{} × {}", thousands(node.runs), thousands(per as u64)) } else { thousands(node.runs) }, TEXT);
                    if node.made > node.need {
                        row("Left over", thousands(node.made - node.need), MUTED);
                    }
                    row("Job time", duration(node.time), TEXT);
                    if reaction {
                        let (badge, color) = owned_badge(node.owned);
                        row("Blueprint", badge, color);
                    }
                });
                ui.add_space(8.0);
                if reaction {
                    ui.label(RichText::new("Formula: reactions have no ME or TE.").color(MUTED).font(font(12.0)));
                } else {
                    // which blueprint: a radio list, or a dropdown when you own more than three
                    let bp = node.recipe.blueprint_id;
                    let options = ownership(sh).options(bp);
                    let now = esi::now_unix();
                    let sel = node.chosen.as_ref().and_then(|c| options.iter().position(|x| x == c));
                    let job = |opt: Option<&BpOption>| opt.and_then(|x| job_for(&sh.jobs, bp, &x.character, x.kind == BpKind::Bpo, now));
                    ui.label(RichText::new("BLUEPRINT").font(font_bold(11.0)).color(MUTED));
                    ui.add_space(2.0);
                    let mut pick: Option<Option<usize>> = None;
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        if options.len() <= 3 {
                            for (i, x) in options.iter().enumerate() {
                                if bp_row(ui, Some(x), sel == Some(i), node.runs, job(Some(x)).as_deref(), false).clicked() {
                                    pick = Some(Some(i));
                                }
                            }
                            if bp_row(ui, None, sel.is_none(), node.runs, None, false).clicked() {
                                pick = Some(None);
                            }
                        } else {
                            let cur = sel.map(|i| &options[i]);
                            let head = bp_row(ui, cur, true, node.runs, job(cur).as_deref(), true);
                            egui::Popup::from_toggle_button_response(&head).width(head.rect.width()).show(|ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                ui.set_width(head.rect.width() - 12.0);
                                for (i, x) in options.iter().enumerate() {
                                    if bp_row(ui, Some(x), sel == Some(i), node.runs, job(Some(x)).as_deref(), false).clicked() {
                                        pick = Some(Some(i));
                                    }
                                }
                                if bp_row(ui, None, sel.is_none(), node.runs, None, false).clicked() {
                                    pick = Some(None);
                                }
                            });
                        }
                    });
                    match pick {
                        Some(Some(i)) => {
                            o.plan.bp.insert(node.product, options[i].choice());
                            changed = true;
                        }
                        Some(None) => {
                            o.plan.bp.insert(node.product, BpChoice::Sim);
                            changed = true;
                        }
                        None => {}
                    }
                    ui.add_space(8.0);
                    let locked = node.chosen.is_some();
                    for (label, te, val, max, step) in [("Material efficiency", false, node.me, 10, 1), ("Time efficiency", true, node.te, 20, 2)] {
                        ui.horizontal(|ui| {
                            // fixed label width so both steppers line up
                            ui.allocate_ui_with_layout(vec2(150.0, 24.0), Layout::left_to_right(Align::Center), |ui| {
                                ui.set_min_width(150.0);
                                if locked {
                                    let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                                    padlock(ui.painter(), r.min, MUTED);
                                }
                                ui.label(label);
                            });
                            if let Some(v) = stepper(ui, val as i32, 0, max, step, !locked) {
                                if te { &mut o.plan.te } else { &mut o.plan.me }.insert(node.product, v as u8);
                                o.plan.bp.insert(node.product, BpChoice::Sim);
                                changed = true;
                            }
                        });
                    }
                    if !locked {
                        ui.horizontal(|ui| {
                            ui.add_space(154.0);
                            let at_max = node.me >= 10 && node.te >= 20;
                            if ui.add_enabled(!at_max, egui::Button::new("Max (ME 10 / TE 20)")).clicked() {
                                o.plan.me.insert(node.product, 10);
                                o.plan.te.insert(node.product, 20);
                                o.plan.bp.insert(node.product, BpChoice::Sim);
                                changed = true;
                            }
                        });
                    }
                    if let Some(c) = &node.chosen
                        && let Some(runs) = c.runs
                        && runs < node.runs
                    {
                        let text = format!("Needs {} runs; this copy has {} left.", thousands(node.runs), thousands(runs));
                        ui.label(RichText::new(text).color(MISSING_WARN).font(font(11.5)));
                    }
                    if node.fallback {
                        ui.label(
                            RichText::new("The blueprint picked for this item wasn't found after the last sync, so your best one is used.")
                                .color(MISSING_WARN)
                                .font(font(11.5)),
                        );
                    }
                    let note = match &node.chosen {
                        Some(c) => format!("Locked to {}'s {} (ME {} / TE {}). Pick Sim to try other values.", c.character, c.kind.label(), c.me, c.te),
                        None if options.is_empty() => {
                            format!("You don't own this blueprint, so it's simulated. Set ME/TE freely; applies to {name} everywhere in this plan.")
                        }
                        None => format!("Simulated blueprint: set ME/TE freely. Applies to {name} everywhere in this plan."),
                    };
                    ui.label(RichText::new(note).color(MUTED).font(font(11.5)));
                }
                ui.add_space(8.0);
                if is_root {
                    ui.label(RichText::new("This is the plan's final product. Set how many to make at the top.").color(MUTED).font(font(11.5)));
                } else {
                    ui.scope(|ui| {
                        ui.set_width(250.0);
                        if shaped_button(ui, "As Input", true, 30.0).clicked() {
                            if graph.merged {
                                o.plan.set_item_as_input(node.product);
                            } else {
                                o.plan.set_as_input(&node.path);
                            }
                            changed = true;
                            close = true;
                        }
                    });
                    let what = if graph.merged {
                        format!("Buy {name} instead of building it, everywhere in this plan.")
                    } else {
                        format!("Collapse this branch: buy {name} instead of building it.")
                    };
                    ui.label(RichText::new(what).color(MUTED).font(font(11.5)));
                    // make this stage the final product, keeping only its branch
                    ui.add_space(8.0);
                    let paths = if graph.merged { o.plan.built_paths_of(node.product) } else { vec![node.path.clone()] };
                    let mut rerooted = o.plan.clone();
                    rerooted.reroot(&paths, node.product, node.need);
                    let kept = plan::graph(&rerooted, &sh.recipes, &ownership(sh), graph.merged).map_or(1, |g| g.nodes.len());
                    let removed = graph.nodes.len().saturating_sub(kept);
                    if shaped_button(ui, "Make this the final output", false, 30.0).clicked() {
                        if has_auto_name(o, &sh.recipes) {
                            rerooted.name = auto_name(&rerooted, &sh.recipes);
                        }
                        o.plan = rerooted;
                        changed = true;
                        close = true;
                        refit = true;
                    }
                    let gone = match removed {
                        1 => "Removes 1 other stage.".to_string(),
                        n => format!("Removes {n} other stages."),
                    };
                    let line = format!("Makes {} {name} the final product with its branch. {gone}", thousands(node.need));
                    ui.label(RichText::new(line).color(MUTED).font(font(11.5)));
                }
            });
        });
        if close {
            self.selected = None;
        }
        if refit {
            self.view.fit = true;
        }
        changed
    }

    // ------------------------------------------------------------------ dialogs
    fn draw_dialogs(&mut self, ctx: &egui::Context, sh: &mut Shared) {
        let mut close = false;
        match &mut self.dialog {
            Dialog::None => {}
            Dialog::NewPlan { search, focus } => {
                let mut picked = None;
                let mut to_collection = false;
                let r = egui::Modal::new(egui::Id::unique("new_plan")).show(ctx, |ui| {
                    ui.set_width(640.0);
                    ui.label(RichText::new("New plan").font(font_bold(17.0)));
                    ui.label(
                        RichText::new("Pick the blueprint to plan. Your favourites are listed first; type to search every blueprint, owned or not.")
                            .color(MUTED)
                            .font(font(12.0)),
                    );
                    ui.add_space(8.0);
                    let edit = ui.add(
                        egui::TextEdit::singleline(search).hint_text("Search blueprints or products…").desired_width(f32::INFINITY).margin(vec2(8.0, 6.0)),
                    );
                    if *focus {
                        edit.request_focus();
                        *focus = false;
                    }
                    ui.add_space(8.0);
                    let q = search.trim().to_lowercase();
                    let favs = &sh.collection.favourites;
                    let rows: Vec<&Entry> = sh
                        .entries
                        .iter()
                        .filter(|e| sh.recipes.for_blueprint(e.id).is_some())
                        .filter(|e| {
                            if q.is_empty() { favs.contains(&e.id) } else { e.name.to_lowercase().contains(&q) || e.product_name.to_lowercase().contains(&q) }
                        })
                        .take(MAX_RESULTS)
                        .collect();
                    ui.label(RichText::new(if q.is_empty() { "★ FAVOURITES" } else { "SEARCH RESULTS" }).font(font_bold(11.0)).color(MUTED));
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().max_height(340.0).min_scrolled_height(340.0).auto_shrink([false, false]).show(ui, |ui| {
                        if rows.is_empty() {
                            ui.add_space(20.0);
                            let msg = if q.is_empty() {
                                "No favourites yet. Star blueprints in Blueprint Collection to see them here.".to_string()
                            } else {
                                format!("No blueprints match “{}”.", search.trim())
                            };
                            ui.label(RichText::new(msg).color(MUTED));
                        }
                        let own = ownership(sh);
                        for e in rows {
                            if blueprint_row(ui, e, own.of(e.id), favs.contains(&e.id), &mut self.icons).clicked() {
                                picked = Some(e.id);
                            }
                        }
                    });
                    ui.add_space(10.0);
                    let mut cancel = false;
                    ui.horizontal(|ui| {
                        let link = ui
                            .add(
                                egui::Label::new(RichText::new("★ Manage favourites in Blueprint Collection ›").color(GOLD).font(font_bold(12.5)))
                                    .sense(Sense::click()),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand);
                        if link.clicked() {
                            to_collection = true;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            cancel = shaped_button(ui, "Cancel", false, 28.0).clicked();
                        });
                    });
                    cancel
                });
                if let Some(bp) = picked {
                    self.dialog = Dialog::None;
                    self.new_plan(sh, bp);
                    return;
                }
                if to_collection {
                    sh.requests.push(Request::OpenTool("collection"));
                    close = true;
                }
                close |= r.inner || r.should_close();
            }
            Dialog::Rename { id, name } => {
                let id = *id;
                let mut done = None;
                let r = egui::Modal::new(egui::Id::unique("rename_plan")).show(ctx, |ui| {
                    ui.set_width(380.0);
                    ui.label(RichText::new("Rename plan").font(font_bold(16.0)));
                    ui.add_space(6.0);
                    let edit = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                    edit.request_focus();
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if shaped_button(ui, "Save", true, 28.0).clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            done = Some(true);
                        }
                        if shaped_button(ui, "Cancel", false, 28.0).clicked() {
                            done = Some(false);
                        }
                    });
                });
                if let Some(ok) = done {
                    if ok && !name.trim().is_empty() {
                        let n = name.trim().to_string();
                        if let Some(p) = self.plans.iter_mut().find(|p| p.id == id) {
                            p.name = n;
                        }
                        self.save_plans();
                    }
                    close = true;
                }
                close |= r.should_close();
            }
            Dialog::Delete { id } => {
                let id = *id;
                let name = self.plans.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
                let mut answer = None;
                let r = egui::Modal::new(egui::Id::unique("delete_plan")).show(ctx, |ui| {
                    ui.set_width(380.0);
                    ui.label(RichText::new("Delete plan?").font(font_bold(16.0)));
                    ui.add_space(6.0);
                    ui.label(format!("“{name}” will be deleted. This can't be undone."));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if shaped_button(ui, "Delete", true, 28.0).clicked() {
                            answer = Some(true);
                        }
                        if shaped_button(ui, "Cancel", false, 28.0).clicked() {
                            answer = Some(false);
                        }
                    });
                });
                if let Some(yes) = answer {
                    if yes {
                        self.plans.retain(|p| p.id != id);
                        self.histories.remove(&id);
                        self.save_plans();
                    }
                    close = true;
                }
                close |= r.should_close();
            }
            Dialog::KeepDraft => {
                let mut answer = None;
                let r = egui::Modal::new(egui::Id::unique("keep_draft")).show(ctx, |ui| {
                    ui.set_width(400.0);
                    ui.label(RichText::new("Keep this plan?").font(font_bold(16.0)));
                    ui.add_space(6.0);
                    ui.label("This plan hasn't been saved yet.");
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if shaped_button(ui, "Save plan", true, 28.0).clicked() {
                            answer = Some(1);
                        }
                        if shaped_button(ui, "Discard", false, 28.0).clicked() {
                            answer = Some(2);
                        }
                        if shaped_button(ui, "Keep editing", false, 28.0).clicked() {
                            answer = Some(3);
                        }
                    });
                });
                match answer {
                    Some(n @ (1 | 2)) => {
                        if n == 1 {
                            self.save_open();
                        } else if let Some(o) = self.open.take() {
                            self.histories.remove(&o.plan.id);
                        }
                        self.dialog = Dialog::None;
                        let to = std::mem::replace(&mut self.pending, Go::Selection);
                        self.arrive(to, sh);
                        return;
                    }
                    Some(_) => {
                        self.start_with = None;
                        close = true;
                    }
                    None => {
                        if r.should_close() {
                            self.start_with = None;
                            close = true;
                        }
                    }
                }
            }
        }
        if close {
            self.dialog = Dialog::None;
        }
    }
}

/// Pale blue for simulated blueprints (no blueprint: ME/TE set by hand, or a reaction formula you
/// don't own): the Sim tag and the stage card's edge.
pub(crate) const SIM: Color32 = Color32::from_rgb(0x9c, 0xcc, 0xf0);

/// Running EVE jobs by blueprint type: the motif to show (manufacturing/reaction, then copying,
/// then ME, then TE research, as in Blueprint Collection) and a line describing it.
fn jobs_by_blueprint(jobs: &[esi::Job], now: i64) -> HashMap<u32, JobInfo> {
    let mut by: HashMap<u32, Vec<&esi::Job>> = HashMap::new();
    for j in jobs.iter().filter(|j| j.is_running(now)) {
        by.entry(j.type_id).or_default().push(j);
    }
    let rank = |a: esi::Activity| match a {
        esi::Activity::Manufacturing | esi::Activity::Reaction => 0,
        esi::Activity::Copying => 1,
        esi::Activity::MeResearch => 2,
        esi::Activity::TeResearch => 3,
    };
    by.into_iter()
        .map(|(bp, mut list)| {
            list.sort_by_key(|j| (rank(j.activity), j.end));
            let j = list[0];
            let motif = match j.activity {
                esi::Activity::Manufacturing | esi::Activity::Reaction => Motif::Cog,
                esi::Activity::Copying => Motif::Rings,
                esi::Activity::MeResearch => Motif::Chevrons { clockwise: true },
                esi::Activity::TeResearch => Motif::Chevrons { clockwise: false },
            };
            let mut line = format!("{} · {} · {} left", j.activity.label(), j.character, esi::format_remaining(j.end - now));
            if list.len() > 1 {
                line.push_str(&format!(" (+{} more)", list.len() - 1));
            }
            (bp, JobInfo { motif, line })
        })
        .collect()
}

/// A character's running job on a blueprint type (the one ending soonest). Copies can't be
/// researched or copied, so for a BPC (`original` false) only manufacturing counts.
fn running_job<'a>(jobs: &'a [esi::Job], bp: u32, character: &str, original: bool, now: i64) -> Option<&'a esi::Job> {
    let fits = |a: esi::Activity| original || matches!(a, esi::Activity::Manufacturing | esi::Activity::Reaction);
    jobs.iter().filter(|j| j.type_id == bp && j.character == character && j.is_running(now) && fits(j.activity)).min_by_key(|j| j.end)
}

/// That job as a line for the picker rows: "TE research · 2d 4h left".
fn job_for(jobs: &[esi::Job], bp: u32, character: &str, original: bool, now: i64) -> Option<String> {
    running_job(jobs, bp, character, original, now).map(|j| format!("{} · {} left", j.activity.label(), esi::format_remaining(j.end - now)))
}

fn job_motif(a: esi::Activity) -> Motif {
    match a {
        esi::Activity::Manufacturing | esi::Activity::Reaction => Motif::Cog,
        esi::Activity::Copying => Motif::Rings,
        esi::Activity::MeResearch => Motif::Chevrons { clockwise: true },
        esi::Activity::TeResearch => Motif::Chevrons { clockwise: false },
    }
}

/// One option in the stage pop-up's blueprint picker (`opt` None = Sim).
fn bp_row(ui: &mut Ui, opt: Option<&BpOption>, on: bool, runs_needed: u64, job: Option<&str>, dropdown: bool) -> egui::Response {
    let h = if job.is_some() { 46.0 } else { 32.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    let bg = if on && !dropdown { SLOT_LIT } else { SLOT };
    let border = if hovered {
        GOLD_PALE
    } else if dropdown {
        Color32::from_rgb(0x4a, 0x44, 0x3e)
    } else if on {
        GOLD
    } else {
        SLOT_BORDER
    };
    shape(p, r, 4.0, 5.0, bg, Stroke::new(1.0, border));
    let y = r.top() + 16.0;
    let mut x = r.left() + 10.0;
    if !dropdown {
        let c = pos2(x + 5.0, y);
        p.circle_stroke(c, 5.5, Stroke::new(1.5, if on { GOLD } else { Color32::from_rgb(0x4a, 0x44, 0x3e) }));
        if on {
            p.circle_filled(c, 3.0, GOLD);
        }
        x += 19.0;
    }
    let (tag, tc) = match opt {
        Some(o) if o.kind == BpKind::Bpo => ("BPO", GOLD),
        Some(_) => ("BPC", GOLD_PALE),
        None => ("SIM", SIM),
    };
    p.text(pos2(x, y), Align2::LEFT_CENTER, tag, font_bold(11.0), tc);
    x += 34.0;
    let mut right = r.right() - if dropdown { 24.0 } else { 10.0 };
    if dropdown {
        let c = pos2(r.right() - 14.0, y);
        p.add(egui::Shape::convex_polygon(vec![c + vec2(-4.0, -2.0), c + vec2(4.0, -2.0), c + vec2(0.0, 3.0)], MUTED, Stroke::NONE));
    }
    // right-hand details: runs (copies), then ME/TE
    if let Some(o) = opt {
        if let Some(runs) = o.runs {
            let short = runs < runs_needed;
            let g = p.layout_no_wrap(format!("{} runs", thousands(runs)), font(11.5), if short { MISSING_WARN } else { MUTED });
            right -= g.size().x;
            p.galley(pos2(right, y - g.size().y / 2.0), g, MUTED);
            right -= 8.0;
        }
        let g = p.layout_no_wrap(format!("ME {} / TE {}", o.me, o.te), font(12.0), MUTED);
        right -= g.size().x;
        p.galley(pos2(right, y - g.size().y / 2.0), g, MUTED);
    } else {
        let g = p.layout_no_wrap("set ME/TE yourself".into(), font(12.0), MUTED);
        right -= g.size().x;
        p.galley(pos2(right, y - g.size().y / 2.0), g, MUTED);
    }
    let who = opt.map_or("Sim (no blueprint)", |o| o.character.as_str());
    p.text(pos2(x, y), Align2::LEFT_CENTER, elide(p, who, font(13.0), right - 8.0 - x), font(13.0), TEXT);
    if let Some(j) = job {
        p.text(pos2(x, r.top() + 33.0), Align2::LEFT_CENTER, elide(p, j, font(11.5), r.right() - 10.0 - x), font(11.5), GOLD_PALE);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// The "Used in…" dropdown under the box after the final product. Returns Some(Some(item, per run))
/// when one is picked, Some(None) to close it.
#[allow(clippy::too_many_arguments)]
fn used_in_popup(
    ctx: &egui::Context,
    at: Rect,
    search: &mut String,
    users: &[(u32, u32)],
    product: u32,
    sh: &Shared,
    icons: &mut Icons,
) -> Option<Option<(u32, u32)>> {
    let mut pick = None;
    let own = ownership(sh);
    let fav = |item: u32| sh.recipes.for_product(item).is_some_and(|r| sh.collection.favourites.contains(&r.blueprint_id));
    let area = egui::Area::new(egui::Id::unique("used_in_popup"))
        .order(egui::Order::Foreground)
        .fixed_pos(at.left_bottom() + vec2(0.0, 24.0))
        .constrain(true)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).inner_margin(10).show(ui, |ui| {
                ui.set_width(340.0);
                ui.label(RichText::new("Used in…").font(font_bold(14.0)));
                ui.label(
                    RichText::new(format!("Items that need {}. Pick one to make it the final product.", sh.recipes.name(product)))
                        .color(MUTED)
                        .font(font(11.5)),
                );
                ui.add_space(4.0);
                let r = ui.add(egui::TextEdit::singleline(search).hint_text("Search items…").desired_width(f32::INFINITY));
                if search.is_empty() && !r.has_focus() && !ui.memory(|m| m.has_focus(r.id)) {
                    r.request_focus();
                }
                ui.add_space(4.0);
                let q = search.to_lowercase();
                let shown: Vec<(u32, u32)> = users.iter().copied().filter(|(t, _)| q.is_empty() || sh.recipes.name(*t).to_lowercase().contains(&q)).collect();
                egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let favs: Vec<(u32, u32)> = if q.is_empty() { shown.iter().copied().filter(|(t, _)| fav(*t)).collect() } else { Vec::new() };
                    let mut section = |ui: &mut Ui, title: &str, list: &[(u32, u32)], star: bool| {
                        if list.is_empty() {
                            return;
                        }
                        ui.label(RichText::new(title).font(font_bold(10.5)).color(MUTED));
                        for &(t, per) in list {
                            let owned = sh.recipes.for_product(t).map_or(Owned::None, |r| own.of(r.blueprint_id));
                            if used_in_row(ui, t, per, owned, star, sh, icons).clicked() {
                                pick = Some(Some((t, per)));
                            }
                        }
                    };
                    section(ui, "FAVOURITES", &favs, true);
                    section(ui, if favs.is_empty() { "ITEMS" } else { "ALL" }, &shown, false);
                    if shown.is_empty() {
                        ui.label(RichText::new("Nothing matches.").color(MUTED));
                    }
                });
            });
        });
    // clicking anywhere else closes it (the box itself toggles it)
    let (clicked, pos) = ctx.input(|i| (i.pointer.any_click(), i.pointer.interact_pos()));
    if pick.is_none() && clicked && pos.is_some_and(|p| !area.response.rect.contains(p) && !at.contains(p)) {
        pick = Some(None);
    }
    pick
}

fn used_in_row(ui: &mut Ui, item: u32, per_run: u32, owned: Owned, star: bool, sh: &Shared, icons: &mut Icons) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        shape(p, r, 4.0, 5.0, SLOT_LIT, Stroke::new(1.0, GOLD_PALE));
    }
    if star {
        p.text(pos2(r.left() + 8.0, r.center().y), Align2::LEFT_CENTER, "★", font(12.0), GOLD);
    }
    let ir = Rect::from_min_size(pos2(r.left() + 24.0, r.center().y - 13.0), Vec2::splat(26.0));
    let name = sh.recipes.name(item);
    match icons.item(item) {
        Some(t) => {
            p.image(t.id(), ir, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
        }
        None => {
            shape_fill(p, ir, 4.0, 4.0, SLOT_LIT);
            let initials: String = name.split_whitespace().take(2).filter_map(|w| w.chars().find(|c| c.is_alphanumeric())).collect();
            p.text(ir.center(), Align2::CENTER_CENTER, initials.to_uppercase(), font_bold(9.0), GOLD_PALE);
        }
    }
    let (badge, bc) = match owned {
        Owned::Original { .. } => ("BPO", GOLD),
        Owned::Copy { .. } => ("BPC", GOLD_PALE),
        Owned::None => ("Not owned", MUTED),
    };
    let bg = p.layout_no_wrap(badge.into(), font_bold(10.5), bc);
    let bx = r.right() - 8.0 - bg.size().x;
    p.galley(pos2(bx, r.center().y - bg.size().y / 2.0), bg, bc);
    let tx = ir.right() + 9.0;
    p.text(pos2(tx, r.top() + 13.0), Align2::LEFT_CENTER, elide(p, name, font(13.0), bx - 8.0 - tx), font(13.0), TEXT);
    p.text(pos2(tx, r.top() + 27.0), Align2::LEFT_CENTER, format!("{} per run", thousands(per_run as u64)), font(11.0), MUTED);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A small padlock, for ME/TE locked to the chosen blueprint.
fn padlock(p: &egui::Painter, at: Pos2, c: Color32) {
    p.rect_filled(Rect::from_min_size(at + vec2(0.0, 5.0), vec2(10.0, 7.0)), 1.0, c);
    let pts: Vec<Pos2> = (0..=12)
        .map(|i| {
            let a = std::f32::consts::PI * (1.0 + i as f32 / 12.0);
            at + vec2(5.0 + a.cos() * 3.2, 5.5 + a.sin() * 4.0)
        })
        .collect();
    p.add(egui::Shape::line(pts, Stroke::new(1.5, c)));
}

/// Everything you own, for working out which blueprint each stage uses.
fn ownership(sh: &Shared) -> Ownership<'_> {
    Ownership { originals: &sh.collection.originals, copies: &sh.copies, details: &sh.details }
}

fn needs_game_data(ui: &mut Ui, sh: &mut Shared) {
    egui::Frame::new()
        .fill(CHARCOAL)
        .stroke(Stroke::new(1.0, pale_gold_a(140)))
        .corner_radius(frame_radius(8))
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("The Industry Planner needs updated game data").font(font_bold(14.0)).color(GOLD));
                    ui.label(
                        RichText::new("Recipes (what every blueprint uses and makes) are added to the game data from this version. It's a one-off download of about 100 MB.")
                            .color(MUTED)
                            .font(font(12.0)),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if shaped_button(ui, "Download game data", true, 30.0).clicked() {
                        sh.requests.push(Request::BuildGameData);
                    }
                });
            });
        });
}

fn plan_icon(p: &egui::Painter, r: Rect, product: u32, sh: &Shared, icons: &mut Icons) {
    if let Some(t) = icons.item(product) {
        p.image(t.id(), r, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
    } else {
        shape_fill(p, r, 6.0, 6.0, SLOT_LIT);
        let name = sh.recipes.name(product);
        let initials: String = name.split_whitespace().take(2).filter_map(|w| w.chars().find(|c| c.is_alphanumeric())).collect();
        p.text(r.center(), Align2::CENTER_CENTER, initials.to_uppercase(), font_bold(13.0), GOLD_PALE);
    }
}

fn owned_badge(owned: Owned) -> (String, Color32) {
    match owned {
        Owned::Original { .. } => ("BPO".into(), GOLD),
        Owned::Copy { runs, .. } => (format!("BPC · {} runs", thousands(runs as u64)), GOLD_PALE),
        Owned::None => ("Not owned".into(), MUTED),
    }
}

fn blueprint_row(ui: &mut Ui, e: &Entry, owned: Owned, fav: bool, icons: &mut Icons) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(r, 0.0, Color32::from_rgb(0x26, 0x23, 0x21));
    }
    p.line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(1.0, Color32::from_white_alpha(12)));
    let ir = Rect::from_min_size(pos2(r.left() + 8.0, r.center().y - 17.0), Vec2::splat(34.0));
    if let Some(t) = icons.get(e) {
        p.image(t.id(), ir, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
    } else {
        shape_fill(p, ir, 5.0, 5.0, SLOT_LIT);
        let initials: String = e.product_name.split_whitespace().take(2).filter_map(|w| w.chars().find(|c| c.is_alphanumeric())).collect();
        p.text(ir.center(), Align2::CENTER_CENTER, initials.to_uppercase(), font_bold(11.0), GOLD_PALE);
    }
    let star = if fav { "★" } else { "☆" };
    p.text(pos2(r.right() - 12.0, r.center().y), Align2::RIGHT_CENTER, star, font(15.0), if fav { GOLD } else { MUTED });
    let (badge, color) = owned_badge(owned);
    let g = p.layout_no_wrap(badge, font_bold(10.5), color);
    let br = Rect::from_min_size(pos2(r.right() - 36.0 - g.size().x - 14.0, r.center().y - 10.0), g.size() + vec2(14.0, 8.0));
    p.rect_stroke(br, 0.0, Stroke::new(1.0, color.gamma_multiply(0.6)), egui::StrokeKind::Inside);
    p.galley(br.min + vec2(7.0, 4.0), g, color);
    let tx = ir.right() + 12.0;
    let tw = br.left() - 12.0 - tx;
    p.text(pos2(tx, r.top() + 16.0), Align2::LEFT_CENTER, elide(p, &e.name, font_bold(13.5), tw), font_bold(13.5), TEXT);
    p.text(pos2(tx, r.top() + 33.0), Align2::LEFT_CENTER, elide(p, &format!("{} · {}", e.group, e.tech), font(11.5), tw), font(11.5), MUTED);
    resp
}

/// What the PI controls asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PiAct {
    Build(u32),
    Buy(u32),
    /// PI Planner ›: open the PI tool for this product, sized to make this many.
    Plan(u32, u64),
    Close,
}

/// A PI product the Industry Planner can offer to build with Planetary Interaction: P1–P4 with a schematic.
fn is_pi_product(sh: &Shared, item: u32) -> bool {
    sh.pi.materials.get(&item).is_some_and(|m| m.tier >= 1) && sh.pi.recipe(item).is_some()
}

/// The PI products this plan buys or builds, with what your colonies are doing for each.
fn pi_slots(sh: &Shared, s: &Shopping, pi_build: &std::collections::BTreeSet<u32>) -> HashMap<u32, PiSlot> {
    let items: Vec<u32> = s.items.iter().map(|i| i.0).filter(|i| is_pi_product(sh, *i)).collect();
    if items.is_empty() {
        return HashMap::new();
    }
    let now = esi::now_unix();
    let per_day = tetherworks_core::colonies::producing_per_day(&sh.pi, sh.colonies.values(), now);
    let live = tetherworks_core::colonies::producing_now(&sh.pi, &sh.colonies, &sh.pi_plans.by_product, now);
    let name = |id: u64| sh.accounts.iter().find(|a| a.character_id == id).map(|a| a.name.clone());
    items
        .into_iter()
        .map(|i| {
            let slot = PiSlot {
                build: pi_build.contains(&i),
                producing_now: live.get(&i).map(|ids| ids.iter().filter_map(|id| name(*id)).collect()).unwrap_or_default(),
                per_day: per_day.get(&i).copied().unwrap_or(0.0),
            };
            (i, slot)
        })
        .collect()
}

/// A small text button for the side panel ("Build", "Buy").
fn small_toggle(ui: &mut Ui, at: Rect, label: &str, tip: &str) -> bool {
    let resp = ui.interact(at, ui.scope_id().with(("pi_toggle", label, at.min.x as i32, at.min.y as i32)), Sense::click());
    let p = ui.painter();
    shape_fill(p, at, 5.0, 5.0, SLOT);
    shape_stroke(p, at, 5.0, 5.0, Stroke::new(1.0, if resp.hovered() { GOLD_PALE } else { Color32::from_rgb(0x4a, 0x44, 0x3e) }));
    p.text(at.center(), Align2::CENTER_CENTER, label, font_bold(11.5), TEXT);
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).clicked()
}

/// The pop-up beside a clicked PI input: Buy / Build, what your colonies are doing, and
/// PI Planner ›. Returns what was chosen.
fn pi_popup(ctx: &egui::Context, at: Rect, item: u32, qty: u64, slot: &PiSlot, sh: &Shared) -> Option<PiAct> {
    let mut act = None;
    egui::Area::new(egui::Id::unique("pi_input_popup")).order(egui::Order::Foreground).fixed_pos(at.right_top() + vec2(10.0, -8.0)).constrain(true).show(ctx, |ui| {
        egui::Frame::popup(ui.style()).inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| {
            ui.set_width(290.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(sh.recipes.name(item)).font(font_bold(15.0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new("×").font(font(16.0)).color(MUTED)).frame(false)).on_hover_text("Close").clicked() {
                        act = Some(PiAct::Close);
                    }
                });
            });
            let tier = sh.pi.tier(item);
            ui.label(RichText::new(format!("P{tier} · {} needed for this plan", thousands(qty))).color(MUTED).font(font(12.0)));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if shaped_button(ui, "Buy", !slot.build, 30.0).on_hover_text("Buy it: it stays in the Shopping list").clicked() && slot.build {
                    act = Some(PiAct::Buy(item));
                }
                if shaped_button(ui, "Build", slot.build, 30.0).on_hover_text("Make it with your planets: it moves to the Planetary Interaction section").clicked()
                    && !slot.build
                {
                    act = Some(PiAct::Build(item));
                }
            });
            ui.add_space(8.0);
            if let Some(line) = slot.now_line() {
                ui.label(RichText::new(format!("● {line}")).color(SUCCESS).font(font_bold(12.0)));
            }
            match slot.day_line() {
                Some(line) => ui.label(RichText::new(line).color(GOLD_PALE).font(font_bold(12.5))),
                None => ui.label(RichText::new("None of your colonies make this yet").color(MUTED).font(font(12.0))),
            };
            ui.add_space(8.0);
            if shaped_button(ui, "PI Planner ›", false, 30.0).on_hover_text("Open the PI Planner to plan making it").clicked() {
                act = Some(PiAct::Plan(item, qty));
            }
        });
    });
    act
}

fn shopping_list(ui: &mut Ui, s: &Shopping, root: &plan::Node, sh: &Shared, icons: &mut Icons, pi: &HashMap<u32, PiSlot>) -> Option<PiAct> {
    let mut act = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Shopping list").font(font_bold(15.0)));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // one click copies the list for EVE's multibuy, Janice etc.; says "Copied ✓" for 2 seconds
            let key = egui::Id::unique("shopping_copied_at");
            let now = ui.input(|i| i.time);
            let copied = ui.ctx().data(|d| d.get_temp::<f64>(key)).is_some_and(|t| now - t < 2.0);
            let label = if copied { "Copied ✓" } else { "Copy list" };
            let r = ui.add_enabled_ui(!s.items.is_empty(), |ui| shaped_button(ui, label, copied, 24.0)).inner;
            if copied {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
            }
            if r.on_hover_text("Copy the list to paste into EVE's multibuy, Janice and similar tools").clicked() {
                ui.ctx().copy_text(plan::shopping_text(s, &sh.recipes));
                ui.ctx().data_mut(|d| d.insert_temp(key, now));
            }
        });
    });
    ui.label(
        RichText::new(format!("Everything to buy for {} × {}, added up across the tree.", thousands(root.need), sh.recipes.name(root.product)))
            .color(MUTED)
            .font(font(12.0)),
    );
    ui.add_space(8.0);
    for &(id, qty, _) in &s.items {
        let slot = pi.get(&id);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), if slot.is_some() { 52.0 } else { 30.0 }), Sense::hover());
        let p = ui.painter();
        p.line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(1.0, Color32::from_white_alpha(12)));
        // a PI product: a second line with what your colonies make, and Build to make it yourself
        let r = if let Some(slot) = slot {
            let top = Rect::from_min_size(r.min, vec2(r.width(), 30.0));
            let line2 = Rect::from_min_max(pos2(r.left() + 31.0, top.bottom()), pos2(r.right(), r.bottom() - 4.0));
            let br = Rect::from_min_size(pos2(r.right() - 50.0, line2.top() - 1.0), vec2(50.0, 20.0));
            let (text, colour) = match (slot.now_line(), slot.day_line()) {
                (Some(now), _) => (format!("● {now}"), SUCCESS),
                (None, Some(day)) => (day, GOLD_PALE),
                _ => (String::new(), MUTED),
            };
            if !text.is_empty() {
                let room = br.left() - 8.0 - line2.left();
                ui.painter().text(pos2(line2.left(), line2.top() + 9.0), Align2::LEFT_CENTER, elide(ui.painter(), &text, font(11.5), room), font(11.5), colour);
            }
            if small_toggle(ui, br, "Build", "Build it with Planetary Interaction instead of buying it") {
                act = Some(PiAct::Build(id));
            }
            top
        } else {
            r
        };
        let p = ui.painter();
        let ir = Rect::from_min_size(pos2(r.left(), r.center().y - 11.0), Vec2::splat(22.0));
        if let Some(t) = icons.item(id) {
            p.image(t.id(), ir, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
        } else {
            shape_fill(p, ir, 4.0, 4.0, SLOT_LIT);
        }
        let qg = p.layout_no_wrap(thousands(qty), font_bold(12.5), TEXT);
        let qx = r.right() - qg.size().x;
        let tx = ir.right() + 9.0;
        let name = elide(p, sh.recipes.name(id), font(12.5), qx - 10.0 - tx);
        p.text(pos2(tx, r.center().y), Align2::LEFT_CENTER, name, font(12.5), TEXT);
        p.galley(pos2(qx, r.center().y - qg.size().y / 2.0), qg, TEXT);
    }
    // what you'll build with Planetary Interaction instead of buying
    if !pi.is_empty() {
        ui.add_space(16.0);
        let (rule, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().line_segment([rule.left_center(), rule.right_center()], Stroke::new(1.0, BORDER));
        ui.add_space(12.0);
        ui.label(RichText::new("Planetary Interaction").font(font_bold(15.0)));
        ui.label(RichText::new("PI items you'll build with your planets instead of buying.").color(MUTED).font(font(12.0)));
        ui.add_space(6.0);
        if s.pi.is_empty() {
            ui.label(RichText::new("Nothing yet. Choose Build on a PI item to make it with your planets.").color(MUTED).font(font(12.0)));
        }
        for &(id, qty) in &s.pi {
            let slot = pi.get(&id).cloned().unwrap_or_default();
            let now = slot.now_line();
            let h = 30.0 + if now.is_some() { 18.0 } else { 0.0 } + 18.0 + 28.0;
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
            let p = ui.painter();
            p.line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(1.0, Color32::from_white_alpha(12)));
            let top = Rect::from_min_size(r.min, vec2(r.width(), 30.0));
            let ir = Rect::from_min_size(pos2(top.left(), top.center().y - 11.0), Vec2::splat(22.0));
            if let Some(t) = icons.item(id) {
                p.image(t.id(), ir, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
            } else {
                shape_fill(p, ir, 4.0, 4.0, SLOT_LIT);
            }
            let qg = p.layout_no_wrap(thousands(qty), font_bold(12.5), TEXT);
            let qx = top.right() - qg.size().x;
            p.text(pos2(ir.right() + 9.0, top.center().y), Align2::LEFT_CENTER, elide(p, sh.recipes.name(id), font(12.5), qx - 10.0 - ir.right() - 9.0), font(12.5), TEXT);
            p.galley(pos2(qx, top.center().y - qg.size().y / 2.0), qg, TEXT);
            let mut y = top.bottom();
            let x = r.left() + 31.0;
            if let Some(now) = now {
                p.text(pos2(x, y + 8.0), Align2::LEFT_CENTER, elide(p, &format!("● {now}"), font(11.5), r.right() - x), font(11.5), SUCCESS);
                y += 18.0;
            }
            // what your colonies make, then Buy and PI Planner › on a line of their own
            let (day, colour) = slot.day_line().map_or(("Not produced yet".to_string(), MUTED), |d| (d, GOLD_PALE));
            p.text(pos2(x, y + 8.0), Align2::LEFT_CENTER, elide(p, &day, font(11.5), r.right() - x), font(11.5), colour);
            y += 18.0;
            let plan_w = p.layout_no_wrap("PI Planner ›".into(), font_bold(11.5), TEXT).size().x + 18.0;
            let plan_r = Rect::from_min_size(pos2(r.right() - plan_w, y + 2.0), vec2(plan_w, 20.0));
            let buy_r = Rect::from_min_size(pos2(plan_r.left() - 6.0 - 40.0, y + 2.0), vec2(40.0, 20.0));
            if small_toggle(ui, plan_r, "PI Planner ›", "Open the PI Planner to plan making it") {
                act = Some(PiAct::Plan(id, qty));
            }
            if small_toggle(ui, buy_r, "Buy", "Buy it instead: it moves back to the Shopping list") {
                act = Some(PiAct::Buy(id));
            }
        }
    }
    ui.add_space(12.0);
    egui::Grid::new("plan_totals").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
        ui.label(RichText::new("Jobs in this plan").color(MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(s.jobs.to_string()).strong()));
        ui.end_row();
        ui.label(RichText::new("Total job time").color(MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(duration(s.time)).strong()));
        ui.end_row();
    });
    ui.add_space(12.0);
    ui.label(
        RichText::new(
            "Tiles with a + can be built: click to add them to the tree. Gold edge = you own the blueprint, blue = simulated.\nBPO / BPC on a tile = you own a blueprint for it.\nJob times use blueprint TE only (no skills or structures); materials use no structure or rig bonuses.",
        )
        .color(MUTED)
        .font(font(11.5)),
    );
    act
}

impl IndustryTool {
    /// The tile's lines about plans (and game data).
    fn plans_summary(&self, sh: &Shared) -> Summary {
        if sh.recipes.is_empty() {
            return Summary {
                dial: None,
                lines: vec![vec![("Needs a game data update".into(), Tone::Gold)], vec![("Open it to download recipes.".into(), Tone::Muted)]],
                feature: None,
            };
        }
        if self.plans.is_empty() {
            return Summary {
                dial: None,
                lines: vec![vec![("No plans yet".into(), Tone::Bold)], vec![("Pick a blueprint to start one.".into(), Tone::Muted)]],
                feature: None,
            };
        }
        let n = self.plans.len();
        let mut lines = vec![vec![(n.to_string(), Tone::Bold), (format!(" saved plan{}", if n == 1 { "" } else { "s" }), Tone::Muted)]];
        if let Some(last) = self.plans.iter().max_by_key(|p| p.edited) {
            lines.push(vec![("Last: ".into(), Tone::Muted), (last.name.clone(), Tone::Pale)]);
        }
        Summary { dial: None, lines, feature: None }
    }
}

/// The running manufacturing job that finishes next (not ready, paused or delivered).
fn next_build(jobs: &[esi::Job], now: i64) -> Option<&esi::Job> {
    jobs.iter()
        .filter(|j| j.activity == esi::Activity::Manufacturing && j.status == "active" && j.end > now)
        .min_by_key(|j| j.end)
}

/// What a job makes, "Procurer ×2" (the blueprint's name if the recipe isn't known).
fn build_name(recipes: &tetherworks_core::recipes::Recipes, job: &esi::Job) -> String {
    let name = match recipes.for_blueprint(job.type_id) {
        Some(r) => recipes.name(r.product_id).to_string(),
        None => recipes.name(job.type_id).trim_end_matches(" Blueprint").to_string(),
    };
    if job.runs > 1 { format!("{name} \u{d7}{}", job.runs) } else { name }
}

/// "3d 4h", "2h 14m", "12m" or "<1m".
fn time_left(secs: i64) -> String {
    let m = secs.max(0) / 60;
    let (d, h, mm) = (m / 1440, m / 60 % 24, m % 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {mm}m")
    } else if mm > 0 {
        format!("{mm}m")
    } else {
        "<1m".to_string()
    }
}

impl Tool for IndustryTool {
    fn id(&self) -> &'static str {
        "industry"
    }

    fn name(&self) -> &'static str {
        "Industry Planner"
    }

    fn tagline(&self) -> &'static str {
        "Full build chains for anything you can make"
    }

    fn icon(&self) -> Icon {
        Icon::Industry
    }

    fn tick(&mut self, sh: &mut Shared) {
        self.icons.poll(&sh.ctx);
        // Tell the other tools which saved plans use each blueprint.
        if self.plans_dirty.get() || self.published_rev != sh.rev {
            let own = ownership(sh);
            let view = plan::plans_view(&self.plans, &sh.recipes, &own);
            if *sh.plans != view {
                sh.plans = std::sync::Arc::new(view);
            }
            self.plans_dirty.set(false);
            self.published_rev = sh.rev;
        }
    }

    fn receive(&mut self, r: Request, from: Option<&'static str>, sh: &mut Shared) {
        let to = match r {
            Request::StartPlan(bp) => Go::Start(bp),
            Request::OpenPlan(id) => Go::Open(id),
            _ => return,
        };
        if matches!(self.dialog, Dialog::NewPlan { .. } | Dialog::Rename { .. } | Dialog::Delete { .. }) {
            self.dialog = Dialog::None;
        }
        if matches!(self.dialog, Dialog::KeepDraft) {
            return; // already asking about a draft
        }
        self.go(to, sh);
        self.back_to = from.filter(|f| *f != "industry");
    }

    fn ui(&mut self, ui: &mut Ui, sh: &mut Shared) {
        let ctx = ui.ctx().clone();
        if matches!(self.dialog, Dialog::None) {
            let (esc, mouse_back) = ctx.input(|i| (i.key_pressed(egui::Key::Escape), i.pointer.button_pressed(egui::PointerButton::Extra1)));
            // Ctrl+Z / Ctrl+Y (or Ctrl+Shift+Z) in the worktree, unless a text box has the keys
            if matches!(self.screen, Screen::Tree) && !ctx.egui_wants_keyboard_input() {
                let (redo, undo) = ctx.input_mut(|i| {
                    let redo =
                        i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Z) || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y);
                    (redo, i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z))
                });
                if redo {
                    self.undo(true);
                } else if undo {
                    self.undo(false);
                }
            }
            match self.screen {
                Screen::Tree if esc && self.used_in.is_some() => self.used_in = None,
                Screen::Tree if esc && self.selected.is_some() => self.selected = None,
                Screen::Tree if mouse_back => self.leave_tree(sh),
                Screen::Selection if mouse_back => sh.requests.push(Request::Home),
                _ => {}
            }
        }
        match self.screen {
            Screen::Selection => {
                egui::CentralPanel::default_margins()
                    .frame(egui::Frame::new().fill(GROUND).inner_margin(egui::Margin { left: 16, right: 16, top: 6, bottom: 0 }))
                    .show(ui, |ui| {
                        sh.update_banner(ui);
                        self.selection(ui, sh);
                    });
            }
            Screen::Tree => self.worktree(ui, sh),
        }
    }

    fn menu(&mut self, ui: &mut Ui, sh: &mut Shared) {
        if ui.add_enabled(!sh.recipes.is_empty(), egui::Button::new("New plan…")).clicked() {
            self.dialog = Dialog::NewPlan { search: String::new(), focus: true };
            ui.close();
        }
        let tree = matches!(self.screen, Screen::Tree);
        if ui.add_enabled(tree && self.can_undo(false), egui::Button::new("Undo").shortcut_text("Ctrl+Z")).clicked() {
            self.undo(false);
            ui.close();
        }
        if ui.add_enabled(tree && self.can_undo(true), egui::Button::new("Redo").shortcut_text("Ctrl+Y")).clicked() {
            self.undo(true);
            ui.close();
        }
        ui.separator();
        if ui.add_enabled(matches!(self.screen, Screen::Tree), egui::Button::new("Plan selection")).clicked() {
            self.go(Go::Selection, sh);
            ui.close();
        }
    }

    fn summary(&self, sh: &Shared) -> Summary {
        let mut s = self.plans_summary(sh);
        // the manufacturing job finishing next, on every character
        let now = esi::now_unix();
        if let Some(job) = next_build(&sh.jobs, now) {
            // its ring and time left move on by the minute
            sh.ctx.request_repaint_after(std::time::Duration::from_secs(30));
            let what = build_name(&sh.recipes, job);
            let left = time_left(job.end - now);
            s.lines.insert(0, vec![("Next build ".into(), Tone::Muted), (left.clone(), Tone::Bold), (" \u{b7} ".into(), Tone::Muted), (what.clone(), Tone::Pale)]);
            let frac = ((now - job.start) as f32 / (job.end - job.start).max(1) as f32).clamp(0.0, 1.0);
            s.feature = Some(Feature::Progress { frac, centre: left, label: what });
        }
        s
    }

    fn modal_open(&self) -> bool {
        !matches!(self.dialog, Dialog::None)
    }

    fn store_settings(&self, s: &mut Settings) {
        s.set("industry_view", if self.compact { "compact" } else { "detailed" });
        s.set("industry_merge", self.merge);
    }

    fn settings_changed(&mut self) -> bool {
        std::mem::take(&mut self.settings_dirty)
    }

    fn save(&mut self) {
        self.save_plans();
    }

    fn dialogs(&mut self, ctx: &egui::Context, sh: &mut Shared) {
        self.draw_dialogs(ctx, sh);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_build_is_the_manufacturing_job_finishing_soonest() {
        let job = |activity, status: &str, start, end| esi::Job { character: "A".into(), type_id: 1, activity, runs: 2, from_level: None, start, end, status: status.into() };
        let jobs = vec![
            job(esi::Activity::Manufacturing, "active", 0, 5_000),
            job(esi::Activity::Manufacturing, "active", 0, 3_000),
            job(esi::Activity::Copying, "active", 0, 1_000),
            job(esi::Activity::Manufacturing, "ready", 0, 500),
            job(esi::Activity::Manufacturing, "active", 0, 900),
            job(esi::Activity::Manufacturing, "paused", 0, 1_200),
        ];
        assert_eq!(next_build(&jobs, 1_000).map(|j| j.end), Some(3_000), "not copying, ready, paused or already finished");
        assert_eq!(next_build(&jobs, 6_000), None);
        assert_eq!(time_left(3 * 86_400 + 4 * 3_600 + 59), "3d 4h");
        assert_eq!(time_left(2 * 3_600 + 14 * 60 + 30), "2h 14m");
        assert_eq!(time_left(12 * 60), "12m");
        assert_eq!(time_left(20), "<1m");
    }

    #[test]
    fn edited_wording() {
        let now = 1_795_900_000;
        assert!(edited_ago(now - 60, now).starts_with("today, "));
        assert_eq!(edited_ago(now - 86_400 - 5, now), "yesterday");
        assert_eq!(edited_ago(now - 3 * 86_400, now), "3 days ago");
        assert_eq!(edited_ago(now - 9 * 86_400, now), "last week");
        assert_eq!(edited_ago(now - 30 * 86_400, now), "4 weeks ago");
    }
}
