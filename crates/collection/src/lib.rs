//! Blueprint Collection: tabs, filters, a virtualised card grid with group headers, and a
//! detail panel. The first tool on Tetherworks's hub, as its own crate (depends only on `tetherworks-core`).

pub mod store;

use tetherworks_core::motifs::{Motif, paint_motif, paint_sweep};
use self::store::{Collection, Edit, State};
use tetherworks_core::tool::{Icon, Summary, Tone, Tool};
use tetherworks_core::esi::{self, Account, SyncResult, SyncedOriginal};
use tetherworks_core::gamedata::{self as data, Entry, ME_MAX, TABS, TE_MAX};
use tetherworks_core::icons::Icons;
use tetherworks_core::settings::Settings;
use tetherworks_core::shared::{CollectionView, PlanRef, Request, Shared};
use tetherworks_core::theme::*;
use tetherworks_core::widgets::*;
use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, Layout, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2, pos2, vec2,
};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) const CARD_W: f32 = 300.0;
pub(crate) const CARD_H: f32 = 196.0;
const GAP: f32 = 10.0;
const CELL_W: f32 = CARD_W + GAP;
const CELL_H: f32 = CARD_H + GAP;
const HEADER_H: f32 = 52.0;
/// Collapsed groups are drawn as compact cards that flow in the same columns as blueprint cards.
const GROUP_H: f32 = 96.0;
const GROUP_CELL_H: f32 = GROUP_H + GAP;
const SLOT_SIZE: f32 = 50.0;

const STATUS: [&str; 10] = [
    "Any status",
    "Missing",
    "Owned",
    "Owned – not fully researched",
    "Fully researched",
    "Duplicates (qty > 1)",
    "Favourites",
    "Ignored",
    "Researching (ME/TE)",
    "In industry (any job)",
];
const MARKET: [&str; 3] = ["Market + non-market", "Market listed only", "Not on market only"];
const SORT: [&str; 4] = ["Sort: Name", "Sort: Group", "Sort: Missing first", "Sort: Owned first"];
const SORT_GROUP: usize = 1;
/// Tiers that normally only exist as copies (BPCs). Hidden by "Hide unobtainable" unless owned.
const UNOBTAINABLE: [&str; 6] = ["Tech II", "Tech III", "Storyline", "Faction", "Officer", "Deadspace"];
const BREADCRUMB_H: f32 = 76.0;
/// Space after an expanded group's cards, with a divider, before the next group.
const GROUP_END_H: f32 = 26.0;

enum Item {
    Header { group: String, category: String, ids: Vec<u32>, collapsed: bool },
    Card(usize), // index into entries
}

enum Row {
    Header(usize),           // item index (an expanded group)
    Cards(usize, usize),     // item range
    Groups(usize, usize),    // item range of collapsed groups, shown as group cards
    GroupEnd,                // divider closing an expanded group
}

enum Dialog {
    None,
    Message { title: String, body: String },
    ConfirmRestore(PathBuf),
}

#[derive(Clone, PartialEq)]
struct Filters {
    tab: usize,
    search: String,
    status: usize,
    tech: Option<String>,
    group: Option<String>,
    market: usize,
    sort: usize,
    hide_ignored: bool,
    /// Hide missing blueprints of tiers that normally only exist as copies (see UNOBTAINABLE).
    /// Owned ones always show.
    hide_unobtainable: bool,
    /// The group (category, section) opened in "Open" mode; only its cards are shown.
    inside: Option<(String, String)>,
    /// Characters whose synced blueprints are shown; None = everything (all characters + hand-ticked).
    chars: Option<BTreeSet<String>>,
}

pub struct CollectionTool {
    dir: PathBuf,
    // Copies of the shared data (cheap `Arc` clones), refreshed when `Shared::rev` changes.
    entries: Arc<Vec<Entry>>,
    accounts: Arc<Vec<Account>>,
    details: Arc<HashMap<u32, Vec<SyncedOriginal>>>,
    jobs: Arc<Vec<esi::Job>>,
    seen_rev: u64,
    coll: Collection,
    /// `coll.revision` last shared with the other tools (see [`CollectionView`]).
    published_rev: Option<u64>,
    icons: Icons,
    f: Filters,
    applied: Option<Filters>,
    /// Collapsed groups as (category, group); remembered between sessions in settings.json.
    collapsed: BTreeSet<(String, String)>,
    collapse_changed: bool,
    /// Clicking a group card opens it (true) or expands it in place (false). Saved in settings.json.
    open_groups: bool,
    settings_dirty: bool,
    /// Scroll position of the group overview, restored when leaving a group.
    overview_scroll: f32,
    pending_scroll: Option<f32>,
    applied_rev: u64,
    items: Vec<Item>,
    shown: usize,
    techs: Vec<String>,
    groups: Vec<String>,
    selected: Option<u32>,
    notes: (u32, String),
    /// The inspector's Notes section is open. Collapsed by default; stays as set for the session.
    notes_open: bool,
    /// Height of the inspector's planner footer content, measured last frame.
    footer_h: f32,
    dialog: Dialog,
    /// Automated screenshot run: animations jump ahead so the sweep is mid-card.
    test: bool,
    animating: bool,
}

impl CollectionTool {
    /// For automated screenshots: BPO_SCREENSHOT=out.png [BPO_TEST_TAB=1] [BPO_TEST_SORT=1] [BPO_TEST_SELECT=id] …
    pub fn new(sh: &Shared) -> Self {
        let dir = sh.dir.clone();
        let mut app = Self {
            coll: Collection::load(dir.join("collection.json")),
            icons: Icons::new(dir.join("icons"), sh.ctx.clone()),
            dir,
            entries: sh.entries.clone(),
            accounts: sh.accounts.clone(),
            details: sh.details.clone(),
            jobs: sh.jobs.clone(),
            seen_rev: sh.rev,
            published_rev: None,
            f: Filters {
                tab: 0,
                search: String::new(),
                status: 0,
                tech: None,
                group: None,
                market: 1, // most blueprints that aren't market listed can't be obtained as BPOs
                sort: SORT_GROUP,
                hide_ignored: true,
                hide_unobtainable: true,
                inside: None,
                chars: None,
            },
            applied: None,
            collapsed: sh.settings.get::<Vec<(String, String)>>("collapsed").unwrap_or_default().into_iter().collect(),
            collapse_changed: false,
            open_groups: sh.settings.get("open_groups").unwrap_or(true),
            settings_dirty: false,
            overview_scroll: 0.0,
            pending_scroll: None,
            applied_rev: 0,
            items: Vec::new(),
            shown: 0,
            techs: Vec::new(),
            groups: Vec::new(),
            selected: None,
            notes: (0, String::new()),
            notes_open: false,
            footer_h: 60.0,
            dialog: Dialog::None,
            test: sh.test,
            animating: false,
        };
        if sh.test {
            let num = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<usize>().ok());
            app.f.tab = num("BPO_TEST_TAB").unwrap_or(0);
            app.f.sort = num("BPO_TEST_SORT").unwrap_or(SORT_GROUP);
            app.f.market = num("BPO_TEST_MARKET").unwrap_or(1);
            app.f.status = num("BPO_TEST_STATUS").unwrap_or(0);
            app.selected = num("BPO_TEST_SELECT").map(|v| v as u32);
            app.f.search = std::env::var("BPO_TEST_SEARCH").unwrap_or_default();
            if let Ok(c) = std::env::var("BPO_TEST_CHARS") {
                app.f.chars = Some(c.split(',').map(str::to_string).collect());
            }
            if std::env::var_os("BPO_TEST_EXPAND_MODE").is_some() {
                app.open_groups = false;
            }
            if let Ok(v) = std::env::var("BPO_TEST_OPEN") {
                // "Category/Group", e.g. "Module/Harvest Equipment"
                if let Some((c, g)) = v.split_once('/') {
                    app.f.inside = Some((c.into(), g.into()));
                }
            }
            if let Ok(g) = std::env::var("BPO_TEST_COLLAPSE") {
                app.collapsed.insert(("Ship".into(), g));
            }
        }
        app.refresh_options();
        app
    }

    /// The hub tile's numbers. Fixed rules, whatever the tool's filters are set to: market listed
    /// only, unobtainable tiers only if owned, ignored left out, all tabs and all characters.
    fn hub_stats(entries: &[Entry], coll: &Collection) -> (usize, usize, usize) {
        let (mut counted, mut owned, mut full) = (0, 0, 0);
        for e in entries.iter().filter(|e| e.market) {
            let s = coll.get(e.id);
            if s.ignored || (UNOBTAINABLE.contains(&e.tech.as_str()) && !s.owned) {
                continue;
            }
            counted += 1;
            owned += s.owned as usize;
            full += s.fully_researched() as usize;
        }
        (counted, owned, full)
    }

    /// Favourites and owned originals, for the other tools.
    fn view(coll: &Collection) -> CollectionView {
        let mut v = CollectionView::default();
        for (&id, s) in &coll.states {
            if s.fav {
                v.favourites.insert(id);
            }
            if s.owned {
                v.originals.insert(id, (s.me, s.te));
            }
        }
        v
    }

    fn tool_menu(&mut self, ui: &mut Ui) {
        if ui.button("Export collection to CSV…").clicked() {
            self.export_csv();
            ui.close();
        }
        if ui.button("Back up collection…").clicked() {
            self.backup();
            ui.close();
        }
        if ui.button("Restore collection from backup…").clicked() {
            ui.close();
            if let Some(p) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file() {
                self.dialog = Dialog::ConfirmRestore(p);
            }
        }
    }

    /// "All characters" or a chosen subset; doesn't touch logins.
    fn character_picker(&mut self, ui: &mut Ui) {
        let all: BTreeSet<String> = self.accounts.iter().map(|a| a.name.clone()).collect();
        let label = match &self.f.chars {
            None => "All characters".to_string(),
            Some(c) if c.len() == 1 => c.iter().next().cloned().unwrap_or_default(),
            Some(c) => format!("{} characters", c.len()),
        };
        egui::ComboBox::from_id_salt("chars").width(170.0).selected_text(label).show_ui(ui, |ui| {
            if ui.selectable_label(self.f.chars.is_none(), "All characters").clicked() {
                self.f.chars = None;
            }
            ui.separator();
            let mut set = self.f.chars.clone().unwrap_or_else(|| all.clone());
            let mut changed = false;
            for name in &all {
                let mut on = set.contains(name);
                if ui.checkbox(&mut on, name).changed() {
                    changed = true;
                    if on {
                        set.insert(name.clone());
                    } else {
                        set.remove(name);
                    }
                }
            }
            if changed {
                self.f.chars = if set.is_empty() || set == all { None } else { Some(set) };
            }
        })
        .response
        .on_hover_text("Show the blueprints of some characters only. Hand-ticked blueprints appear under All characters.");
    }




    fn set_collapsed(&mut self, keys: Vec<(String, String)>, collapse: bool) {
        for k in keys {
            if collapse {
                self.collapsed.insert(k);
            } else {
                self.collapsed.remove(&k);
            }
        }
        self.collapse_changed = true;
        self.settings_dirty = true;
    }

    fn visible_group_keys(&self) -> Vec<(String, String)> {
        self.items
            .iter()
            .filter_map(|it| match it {
                Item::Header { group, category, .. } => Some((category.clone(), group.clone())),
                _ => None,
            })
            .collect()
    }

    fn entry_by_id(&self, id: u32) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    fn in_tab(&self, e: &Entry) -> bool {
        self.f.tab == 0 || e.tab == TABS[self.f.tab]
    }

    fn refresh_options(&mut self) {
        let techs: BTreeSet<String> = self.entries.iter().map(|e| e.tech.clone()).collect();
        self.techs = techs.into_iter().collect();
        let groups: BTreeSet<String> =
            self.entries.iter().filter(|e| self.in_tab(e)).map(|e| e.section.clone()).collect();
        self.groups = groups.into_iter().collect();
        if self.f.group.as_ref().is_some_and(|g| !self.groups.contains(g)) {
            self.f.group = None;
        }
    }

    // ------------------------------------------------------------------ filtering
    fn matches(&self, e: &Entry, q: &str) -> bool {
        let f = &self.f;
        if !self.in_tab(e) {
            return false;
        }
        if !q.is_empty()
            && !e.name.to_lowercase().contains(q)
            && !e.product_name.to_lowercase().contains(q)
            && !e.group.to_lowercase().contains(q)
            && !e.section.to_lowercase().contains(q)
        {
            return false;
        }
        if f.tech.as_ref().is_some_and(|t| *t != e.tech) || f.group.as_ref().is_some_and(|g| *g != e.section) {
            return false;
        }
        if (f.market == 1 && !e.market) || (f.market == 2 && e.market) {
            return false;
        }
        if f.inside.as_ref().is_some_and(|(c, g)| *c != e.category || *g != e.section) {
            return false;
        }
        if self.hides_unobtainable(e) {
            return false;
        }
        let s = &self.view_state(e.id);
        if f.hide_ignored && s.ignored && f.status != 7 {
            return false;
        }
        match f.status {
            1 => !s.owned,
            2 => s.owned,
            3 => s.owned && !s.fully_researched(),
            4 => s.fully_researched(),
            5 => s.qty > 1,
            6 => s.fav,
            7 => s.ignored,
            8 => self
                .jobs_for(e.id)
                .iter()
                .any(|j| matches!(j.activity, esi::Activity::MeResearch | esi::Activity::TeResearch)),
            9 => !self.jobs_for(e.id).is_empty(),
            _ => true,
        }
    }

    /// Rebuild the visible list when filters change (not on every tick, so a card you
    /// just ticked doesn't vanish from under the mouse while a status filter is on).
    fn refilter_if_needed(&mut self, force: bool) {
        if !force && !self.collapse_changed && self.applied.as_ref() == Some(&self.f) {
            return;
        }
        self.collapse_changed = false;
        if self.applied.as_ref().is_none_or(|a| a.tab != self.f.tab) {
            self.refresh_options();
        }
        let q = self.f.search.trim().to_lowercase();
        let mut idx: Vec<usize> = (0..self.entries.len()).filter(|&i| self.matches(&self.entries[i], &q)).collect();
        let key = |i: &usize| self.entries[*i].name.to_lowercase();
        match self.f.sort {
            SORT_GROUP => idx.sort_by_cached_key(|i| {
                let e = &self.entries[*i];
                // Ships follow the in-game ship tree; other sections are alphabetical,
                // with cards of the same item group kept together inside a section.
                (
                    e.category.to_lowercase(),
                    data::group_rank(&e.category, &e.section),
                    e.section.to_lowercase(),
                    e.group.to_lowercase(),
                    e.name.to_lowercase(),
                )
            }),
            2 | 3 => {
                let missing_first = self.f.sort == 2;
                idx.sort_by_cached_key(|i| (self.view_state(self.entries[*i].id).owned == missing_first, key(i)))
            }
            _ => idx.sort_by_cached_key(key),
        }
        self.shown = idx.len();
        self.items.clear();
        let mut header: Option<usize> = None; // index of the current group's header in items
        for i in idx {
            if self.f.sort == SORT_GROUP && self.f.inside.is_none() {
                let e = &self.entries[i];
                let same = header.is_some_and(|h| {
                    matches!(&self.items[h], Item::Header { group, category, .. } if *group == e.section && *category == e.category)
                });
                if !same {
                    let collapsed =
                        self.open_groups || self.collapsed.contains(&(e.category.clone(), e.section.clone()));
                    self.items.push(Item::Header {
                        group: e.section.clone(),
                        category: e.category.clone(),
                        ids: Vec::new(),
                        collapsed,
                    });
                    header = Some(self.items.len() - 1);
                }
                if let Some(Item::Header { ids, collapsed, .. }) = header.map(|h| &mut self.items[h]) {
                    ids.push(e.id);
                    if *collapsed {
                        continue; // count it in the header, but don't show the card
                    }
                }
            }
            self.items.push(Item::Card(i));
        }
        self.applied = Some(self.f.clone());
        self.applied_rev = self.coll.revision;
    }

    fn layout_rows(&self, cols: usize) -> Vec<(Row, f32, f32)> {
        let mut rows = Vec::new();
        let mut y = 0.0;
        let mut i = 0;
        while i < self.items.len() {
            match self.items[i] {
                Item::Header { collapsed: true, .. } => {
                    let start = i;
                    while i < self.items.len()
                        && i - start < cols
                        && matches!(self.items[i], Item::Header { collapsed: true, .. })
                    {
                        i += 1;
                    }
                    rows.push((Row::Groups(start, i), y, GROUP_CELL_H));
                    y += GROUP_CELL_H;
                }
                Item::Header { .. } => {
                    rows.push((Row::Header(i), y, HEADER_H));
                    y += HEADER_H;
                    i += 1;
                }
                Item::Card(_) => {
                    let start = i;
                    while i < self.items.len() && i - start < cols && matches!(self.items[i], Item::Card(_)) {
                        i += 1;
                    }
                    rows.push((Row::Cards(start, i), y, CELL_H));
                    y += CELL_H;
                    // An expanded group's cards end here and another group follows.
                    if matches!(self.items.get(i), Some(Item::Header { .. })) {
                        rows.push((Row::GroupEnd, y, GROUP_END_H));
                        y += GROUP_END_H;
                    }
                }
            }
        }
        rows
    }

    // ------------------------------------------------------------------ data actions


    fn export_csv(&mut self) {
        let Some(path) = rfd::FileDialog::new().set_file_name("bpo_collection.csv").add_filter("CSV", &["csv"]).save_file()
        else {
            return;
        };
        self.dialog = match store::export_csv(&path, &self.entries, &self.coll) {
            Ok(()) => Dialog::Message { title: "Exported".into(), body: format!("Saved to {}", path.display()) },
            Err(e) => Dialog::Message { title: "Export failed".into(), body: e.to_string() },
        };
    }

    fn backup(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_file_name("bpo_collection_backup.json")
            .add_filter("JSON", &["json"])
            .save_file()
        else {
            return;
        };
        self.coll.save();
        if let Err(e) = std::fs::copy(self.dir.join("collection.json"), &path) {
            self.dialog = Dialog::Message { title: "Backup failed".into(), body: e.to_string() };
        }
    }


    // ------------------------------------------------------------------ UI: top area

    /// What a card shows. With a character view active, ownership and ME/TE come only from
    /// those characters' synced originals; favourites, notes and ignores are kept.
    fn view_state(&self, id: u32) -> State {
        let mut s = self.coll.get(id).clone();
        let Some(chars) = &self.f.chars else { return s };
        let mut qty = 0;
        let (mut me, mut te) = (0, 0);
        for d in self.details.get(&id).into_iter().flatten().filter(|d| chars.contains(&d.character)) {
            qty += d.count;
            me = me.max(d.me);
            te = te.max(d.te);
        }
        s.owned = qty > 0;
        s.qty = qty;
        s.me = me;
        s.te = te;
        s.synced = s.owned;
        s
    }

    /// Industry jobs using this blueprint, for the characters in view. Soonest first.
    fn jobs_for(&self, id: u32) -> Vec<&esi::Job> {
        let mut v: Vec<&esi::Job> = self
            .jobs
            .iter()
            .filter(|j| j.type_id == id && self.f.chars.as_ref().is_none_or(|c| c.contains(&j.character)))
            .collect();
        v.sort_by_key(|j| j.end);
        v
    }

    fn character_view_active(&self) -> bool {
        self.f.chars.is_some()
    }

    /// Hidden by "Hide unobtainable": a missing blueprint of a tier that normally only exists
    /// as copies. Owned ones always show.
    fn hides_unobtainable(&self, e: &Entry) -> bool {
        self.f.hide_unobtainable && UNOBTAINABLE.contains(&e.tech.as_str()) && !self.view_state(e.id).owned
    }

    fn stats_text(&self) -> (usize, usize, usize) {
        let (mut counted, mut owned, mut full) = (0, 0, 0);
        // Respect the market filter, so "market listed only" gives an achievable total.
        let market_ok = |e: &Entry| match self.f.market {
            1 => e.market,
            2 => !e.market,
            _ => true,
        };
        for e in self.entries.iter().filter(|e| self.in_tab(e) && market_ok(e) && !self.hides_unobtainable(e)) {
            let s = self.view_state(e.id);
            if s.ignored {
                continue;
            }
            counted += 1;
            owned += s.owned as usize;
            full += s.fully_researched() as usize;
        }
        (counted, owned, full)
    }

    fn header_area(&mut self, ui: &mut Ui, sh: &mut Shared) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if home_button(ui).on_hover_text("Back to the hub (Ctrl+H)").clicked() {
                sh.requests.push(Request::Home);
            }
            ui.label(RichText::new("›").font(font_bold(22.0)).color(MUTED));
            ui.label(RichText::new("Blueprint Collection").font(font_bold(26.0)));
            ui.add_space(16.0);
            let (counted, owned, full) = self.stats_text();
            let label = if self.f.tab == 0 { "All categories" } else { TABS[self.f.tab] };
            let pct = if counted > 0 { owned as f32 * 100.0 / counted as f32 } else { 0.0 };
            ui.label(RichText::new(format!("{label}:")).color(MUTED));
            ui.label(RichText::new(format!("{owned}")).font(font_bold(14.0)));
            ui.label(RichText::new(format!("/ {counted} owned ({pct:.1}%)")).color(MUTED));
            ui.label(RichText::new("·").color(MUTED));
            ui.label(RichText::new(format!("{full} fully researched")).color(GOLD));
            let in_industry: BTreeSet<u32> = self
                .jobs
                .iter()
                .filter(|j| self.f.chars.as_ref().is_none_or(|c| c.contains(&j.character)))
                .map(|j| j.type_id)
                .collect();
            if !in_industry.is_empty() {
                ui.label(RichText::new("·").color(MUTED));
                ui.label(RichText::new(format!("{} in industry", in_industry.len())).color(GOLD_PALE));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.accounts.is_empty() {
                    if ui.button("Log in with EVE").on_hover_text("Fill in your collection from your characters' blueprints").clicked() {
                        sh.start_login();
                    }
                } else {
                    let names: Vec<_> = self.accounts.iter().map(|a| a.name.as_str()).collect();
                    let sync_btn = ui
                        .add_enabled(sh.sync.is_none(), egui::Button::new("Sync"))
                        .on_hover_text(format!("Read blueprints from: {}", names.join(", ")));
                    if sync_btn.clicked() {
                        sh.start_sync(true);
                    }
                    if sh.sync.is_some() {
                        ui.spinner();
                    }
                    let color = if sh.sync_failed { MISSING_WARN } else { MUTED };
                    // Keep the status short so it can't push the header around; details on hover.
                    let status = ui.add(egui::Label::new(RichText::new(&sh.sync_status).color(color)).truncate());
                    if !sh.sync_detail.is_empty() {
                        status.on_hover_text(&sh.sync_detail);
                    }
                    if self.accounts.len() > 1 {
                        self.character_picker(ui);
                    }
                }
            });
        });
        ui.add_space(4.0);

        // tabs + search
        ui.horizontal(|ui| {
            for (i, name) in TABS.iter().enumerate() {
                let on = self.f.tab == i;
                if shaped_button(ui, name, on, 30.0).clicked() && self.f.tab != i {
                    self.f.tab = i;
                    self.leave_group();
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.f.search)
                        .hint_text(match &self.f.inside {
                            Some((_, g)) => format!("Search in {g}…"),
                            None => "Search blueprint or product…".to_string(),
                        })
                        .desired_width(260.0)
                        .margin(vec2(8.0, 6.0)),
                );
                ui.label(RichText::new(format!("Showing {}", self.shown)).color(MUTED));
            });
        });

        // filters (wrap onto a second line in narrow windows)
        ui.horizontal_wrapped(|ui| {
            combo(ui, "status", 150.0, &mut self.f.status, &STATUS);
            // With unobtainable tiers hidden only Tech I is left, so the tech filter is hidden too.
            if !self.f.hide_unobtainable {
                let tech_label = self.f.tech.clone().unwrap_or_else(|| "Any tech".into());
                egui::ComboBox::from_id_salt("tech").width(100.0).selected_text(tech_label).show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.f.tech, None, "Any tech");
                    for t in &self.techs {
                        ui.selectable_value(&mut self.f.tech, Some(t.clone()), t);
                    }
                });
            }
            let group_label = self.f.group.clone().unwrap_or_else(|| "Any group".into());
            egui::ComboBox::from_id_salt("group").width(160.0).height(400.0).selected_text(group_label).show_ui(
                ui,
                |ui| {
                    ui.selectable_value(&mut self.f.group, None, "Any group");
                    for g in &self.groups {
                        ui.selectable_value(&mut self.f.group, Some(g.clone()), g);
                    }
                },
            );
            combo(ui, "market", 150.0, &mut self.f.market, &MARKET);
            combo(ui, "sort", 120.0, &mut self.f.sort, &SORT);
            if self.f.sort == SORT_GROUP {
                self.click_group_switch(ui);
            }
            if self.f.sort == SORT_GROUP && !self.open_groups && self.f.inside.is_none() {
                if shaped_button(ui, "Expand all", false, 26.0).clicked() {
                    let keys = self.visible_group_keys();
                    self.set_collapsed(keys, false);
                }
                if shaped_button(ui, "Collapse all", false, 26.0).clicked() {
                    let keys = self.visible_group_keys();
                    self.set_collapsed(keys, true);
                }
            }
            ui.checkbox(&mut self.f.hide_ignored, "Hide ignored");
            let was = self.f.hide_unobtainable;
            ui.checkbox(&mut self.f.hide_unobtainable, "Hide unobtainable").on_hover_text(
                "Tech II, Tech III, Storyline, Faction, Officer and Deadspace blueprints normally only \
                 exist as copies (BPCs), apart from rare event or legacy BPOs. Ones you own always show.",
            );
            if self.f.hide_unobtainable && !was {
                self.f.tech = None; // the tech filter is hidden now, so don't leave it applied
            }
        });
        ui.add_space(6.0);
    }

    // ------------------------------------------------------------------ UI: grid
    fn grid(&mut self, ui: &mut Ui) {
        if self.entries.is_empty() {
            ui.add_space(60.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No blueprint data yet").font(font_bold(18.0)));
                ui.label(RichText::new("Use File › Download / update game data to get started.").color(MUTED));
            });
            return;
        }
        self.animating = false;
        if self.f.inside.is_some() {
            self.breadcrumb(ui);
            ui.add_space(8.0);
        }
        let width = ui.available_width();
        let cols = ((width + 2.0) / CELL_W).floor().max(1.0) as usize;
        let rows = self.layout_rows(cols);
        let total_h = rows.last().map(|(_, y, h)| y + h).unwrap_or(0.0);
        let mut edits: Vec<(u32, Edit)> = Vec::new();
        let mut select: Option<u32> = None;
        let mut toggle: Option<((String, String), bool)> = None;
        let mut open: Option<(String, String)> = None;
        let mut group_anim = false;
        let shift = ui.input(|i| i.modifiers.shift);

        let mut scroll = egui::ScrollArea::vertical().auto_shrink(false).wheel_scroll_multiplier(vec2(1.0, 1.6));
        if let Some(y) = self.pending_scroll.take() {
            scroll = scroll.vertical_scroll_offset(y);
        }
        let out = scroll.show_viewport(
            ui,
            |ui, viewport| {
                ui.set_height(total_h);
                let origin = ui.max_rect().min;
                for (row, y, h) in &rows {
                    if y + h < viewport.min.y || *y > viewport.max.y {
                        continue;
                    }
                    match row {
                        Row::Header(i) => {
                            if let Item::Header { group, category, ids, collapsed } = &self.items[*i] {
                                let rect = Rect::from_min_size(origin + vec2(0.0, *y), vec2(cols as f32 * CELL_W, HEADER_H));
                                if self.header(ui, rect, group, category, ids, *collapsed) {
                                    toggle = Some(((category.clone(), group.clone()), !*collapsed));
                                }
                            }
                        }
                        Row::GroupEnd => {
                            let left = origin.x + GAP / 2.0 + 2.0;
                            let right = origin.x + cols as f32 * CELL_W - GAP / 2.0 - 2.0;
                            paint_divider(ui.painter(), left, right, origin.y + y + GROUP_END_H / 2.0);
                        }
                        Row::Groups(a, b) => {
                            for (col, item) in (*a..*b).enumerate() {
                                if let Item::Header { group, category, ids, .. } = &self.items[item] {
                                    let rect = Rect::from_min_size(
                                        origin + vec2(col as f32 * CELL_W + GAP / 2.0, y + GAP / 2.0),
                                        vec2(CARD_W, GROUP_H),
                                    );
                                    let (clicked, anim) = self.group_card(ui, rect, group, category, ids);
                                    group_anim |= anim;
                                    if clicked {
                                        if self.open_groups {
                                            open = Some((category.clone(), group.clone()));
                                        } else {
                                            toggle = Some(((category.clone(), group.clone()), false));
                                        }
                                    }
                                }
                            }
                        }
                        Row::Cards(a, b) => {
                            for (col, item) in (*a..*b).enumerate() {
                                if let Item::Card(ei) = self.items[item] {
                                    let rect = Rect::from_min_size(
                                        origin + vec2(col as f32 * CELL_W + GAP / 2.0, y + GAP / 2.0),
                                        vec2(CARD_W, CARD_H),
                                    );
                                    self.card(ui, rect, ei, shift, &mut edits, &mut select);
                                }
                            }
                        }
                    }
                }
            },
        );
        if group_anim {
            self.animating = true;
        }
        if self.f.inside.is_none() {
            self.overview_scroll = out.state.clamped_offset().y;
        }
        if let Some(key) = open {
            self.f.inside = Some(key);
            self.pending_scroll = Some(0.0);
        }
        for (id, edit) in edits {
            self.coll.edit(id, edit);
        }
        if self.animating {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
        }
        if select.is_some() {
            self.selected = select;
        }
        if let Some((key, collapse)) = toggle {
            self.set_collapsed(vec![key], collapse);
        }
    }

    /// Draws a group header; returns true when it was clicked (to collapse/expand).
    fn header(&self, ui: &mut Ui, rect: Rect, group: &str, category: &str, ids: &[u32], collapsed: bool) -> bool {
        let r = Rect::from_min_max(rect.min + vec2(GAP / 2.0 + 2.0, 0.0), rect.max - vec2(GAP / 2.0 + 2.0, 0.0));
        let resp = ui
            .interact(r, ui.scope_id().with(("header", category, group)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(if collapsed { "Click to expand" } else { "Click to collapse" });
        let p = ui.painter();
        let states: Vec<_> = ids.iter().map(|i| self.view_state(*i)).collect();
        let owned = states.iter().filter(|s| s.owned).count();
        let full = states.iter().filter(|s| s.fully_researched()).count();
        let complete = !ids.is_empty() && owned == ids.len();
        let mid = r.top() + 27.0;
        // chevron: points right when collapsed, down when open
        let c = pos2(r.left() + 6.0, mid);
        let pts = if collapsed {
            vec![c + vec2(-3.0, -5.0), c + vec2(3.5, 0.0), c + vec2(-3.0, 5.0)]
        } else {
            vec![c + vec2(-5.0, -3.0), c + vec2(5.0, -3.0), c + vec2(0.0, 3.5)]
        };
        let chevron = if resp.hovered() { GOLD_PALE } else { MUTED };
        p.add(egui::Shape::convex_polygon(pts, chevron, Stroke::NONE));
        let title_color = if resp.hovered() { GOLD_PALE } else { TEXT };
        let title = p.text(pos2(r.left() + 20.0, mid), Align2::LEFT_CENTER, group, font_bold(17.0), title_color);
        p.text(pos2(title.right() + 12.0, mid + 1.0), Align2::LEFT_CENTER, category.to_uppercase(), font(11.0), MUTED);
        // progress bar + count
        let bar = Rect::from_min_size(pos2(r.right() - 120.0, mid - 2.5), vec2(120.0, 5.0));
        p.rect_filled(bar, 3, SLOT);
        if owned > 0 {
            let w = bar.width() * owned as f32 / ids.len() as f32;
            p.rect_filled(Rect::from_min_size(bar.min, vec2(w, bar.height())), 3, if complete { GOLD } else { GOLD_PALE });
        }
        let mut count = format!("{owned} / {} owned", ids.len());
        if full > 0 {
            count += &format!("  ·  {full} researched");
        }
        p.text(pos2(bar.left() - 12.0, mid), Align2::RIGHT_CENTER, count, font_bold(12.5), if complete { GOLD } else { MUTED });
        paint_divider(p, r.left(), r.right(), r.bottom() - 8.0);
        resp.clicked()
    }

    /// Draws a collapsed group as a card with a progress dial; returns true when clicked (to expand).
    /// Returns (clicked, animating).
    fn group_card(&self, ui: &mut Ui, rect: Rect, group: &str, category: &str, ids: &[u32]) -> (bool, bool) {
        let resp = ui
            .interact(rect, ui.scope_id().with(("group", category, group)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(if self.open_groups { "Click to open" } else { "Click to expand" });
        let total = ids.len();
        let states: Vec<_> = ids.iter().map(|i| self.view_state(*i)).collect();
        let owned = states.iter().filter(|s| s.owned).count();
        let full = states.iter().filter(|s| s.fully_researched()).count();
        let complete = total > 0 && owned == total;
        let frac = |n: usize| if total == 0 { 0.0 } else { n as f32 / total as f32 };

        let p = ui.painter_at(rect.expand(2.0));
        let border = if complete {
            GOLD
        } else if resp.hovered() {
            Color32::from_rgb(0x4a, 0x44, 0x3e)
        } else {
            BORDER
        };
        shape_fill(&p, rect, 10.0, CUT, if owned > 0 { CARD_OWNED } else { CHARCOAL });
        // Same sweep as blueprint cards while any blueprint in the group is being ME/TE researched.
        let now = esi::now_unix();
        let researching = animations()
            && ids.iter().any(|id| {
                self.jobs_for(*id).iter().any(|j| {
                    j.is_running(now) && matches!(j.activity, esi::Activity::MeResearch | esi::Activity::TeResearch)
                })
            });
        if researching {
            let t = ui.input(|i| i.time) as f32 + if self.test { 2.6 } else { 0.0 };
            paint_sweep(&ui.painter_at(rect.shrink(1.0)), rect, t);
        }
        shape_stroke(&p, rect, 10.0, CUT, Stroke::new(if complete { 2.0 } else { 1.2 }, border));

        let c = pos2(rect.left() + 16.0 + DIAL_R, rect.center().y);
        paint_dial(&p, c, frac(owned), frac(full), complete);

        // text
        let tx = c.x + DIAL_R + 18.0;
        let tw = rect.right() - tx - 12.0;
        let title_color = if resp.hovered() { GOLD_PALE } else { TEXT };
        let name = elide(&p, group, font_bold(15.0), tw);
        p.text(pos2(tx, rect.top() + 24.0), Align2::LEFT_CENTER, name, font_bold(15.0), title_color);
        p.text(pos2(tx, rect.top() + 43.0), Align2::LEFT_CENTER, category.to_uppercase(), font(10.5), MUTED);
        paint_legend(&p, pos2(tx, rect.bottom() - 33.0), owned, total, full);
        (resp.clicked(), researching)
    }

    /// The bar shown above an opened group: Back, where you are, and the group's progress.
    fn breadcrumb(&mut self, ui: &mut Ui) {
        let Some((category, group)) = self.f.inside.clone() else { return };
        let ids: Vec<u32> = self
            .items
            .iter()
            .filter_map(|it| match it {
                Item::Card(ei) => Some(self.entries[*ei].id),
                _ => None,
            })
            .collect();
        let states: Vec<_> = ids.iter().map(|i| self.view_state(*i)).collect();
        let total = ids.len();
        let owned = states.iter().filter(|s| s.owned).count();
        let full = states.iter().filter(|s| s.fully_researched()).count();
        let frac = |n: usize| if total == 0 { 0.0 } else { n as f32 / total as f32 };

        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width() - 8.0, BREADCRUMB_H), Sense::hover());
        let p = ui.painter_at(rect.expand(2.0));
        shape(&p, rect, 10.0, CUT, CHARCOAL, Stroke::new(1.0, BORDER));

        let back_r = Rect::from_min_size(pos2(rect.left() + 14.0, rect.center().y - 16.0), vec2(84.0, 32.0));
        let back = ui
            .interact(back_r, ui.scope_id().with("back"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Back to all groups (Esc)");
        let hot = back.hovered();
        shape(&p, back_r, 7.0, CUT_SMALL, SLOT, Stroke::new(1.0, if hot { GOLD_PALE } else { SLOT_BORDER }));
        p.text(back_r.center(), Align2::CENTER_CENTER, "← Back", font_bold(13.5), if hot { GOLD_PALE } else { TEXT });

        let tab = if self.f.tab == 0 { category.as_str() } else { TABS[self.f.tab] };
        let crumb = p.text(pos2(back_r.right() + 16.0, rect.center().y + 1.0), Align2::LEFT_CENTER, format!("{tab} ›"), font(13.0), MUTED);
        p.text(pos2(crumb.right() + 6.0, rect.center().y), Align2::LEFT_CENTER, &group, font_bold(18.0), TEXT);

        let c = pos2(rect.right() - 18.0 - DIAL_R, rect.center().y);
        paint_dial(&p, c, frac(owned), frac(full), total > 0 && owned == total);
        paint_legend(&p, pos2(c.x - DIAL_R - 150.0, rect.center().y - 9.0), owned, total, full);

        if back.clicked() {
            self.leave_group();
        }
    }

    fn leave_group(&mut self) {
        if self.f.inside.take().is_some() {
            self.pending_scroll = Some(self.overview_scroll);
        }
    }

    /// "Click group: Expand | Open" switch.
    fn click_group_switch(&mut self, ui: &mut Ui) {
        ui.label(RichText::new("Click group").color(MUTED));
        for (label, open) in [("Expand", false), ("Open", true)] {
            let on = self.open_groups == open;
            let hint = if open { "Clicking a group shows only its blueprints" } else { "Clicking a group expands it in place" };
            if shaped_button(ui, label, on, 26.0).on_hover_text(hint).clicked() && !on {
                self.open_groups = open;
                self.leave_group();
                self.collapse_changed = true;
                self.settings_dirty = true;
            }
        }
    }

    fn slot(
        p: &egui::Painter,
        r: Rect,
        label: &str,
        value: &str,
        lit: bool,
        maxed: bool,
        frac: Option<f32>,
        badge: Option<String>,
    ) {
        let (bg, border) = if maxed {
            (SLOT_GOLD, GOLD)
        } else if lit {
            (SLOT_LIT, pale_gold_a(140))
        } else {
            (SLOT, SLOT_BORDER)
        };
        shape(p, r, 9.0, CUT_SMALL, bg, Stroke::new(1.4, border));
        p.text(pos2(r.center().x, r.top() + 10.0), Align2::CENTER_CENTER, label, font(10.5), if lit || maxed { TEXT } else { MUTED });
        let vc = if maxed { GOLD } else if lit { TEXT } else { MUTED };
        // Shrink long values like "10→20" so they stay clear of the slot edges.
        let size = [14.0, 12.5, 11.0]
            .into_iter()
            .find(|sz| p.layout_no_wrap(value.to_string(), font_bold(*sz), vc).size().x <= r.width() - 10.0)
            .unwrap_or(10.0);
        p.text(pos2(r.center().x, r.top() + 28.0), Align2::CENTER_CENTER, value, font_bold(size), vc);
        if let Some(frac) = frac {
            let bar = Rect::from_min_size(pos2(r.left() + 7.0, r.bottom() - 9.0), vec2(r.width() - 14.0, 4.0));
            p.rect_filled(bar, 1, Color32::from_black_alpha(120));
            if frac > 0.0 {
                p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * frac, 4.0)), 1, if maxed { GOLD } else { GOLD_PALE });
            }
        }
        if let Some(b) = badge {
            let g = p.layout_no_wrap(b, font_bold(11.0), TEXT);
            let w = g.size().x + 10.0;
            let br = Rect::from_min_size(pos2(r.right() - w + 5.0, r.top() - 6.0), vec2(w, 16.0));
            shape(p, br, 5.0, 4.0, Color32::from_rgb(0x0d, 0x0c, 0x0b), Stroke::new(1.0, SLOT_BORDER));
            p.galley(br.center() - g.size() / 2.0, g, TEXT);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn card(&mut self, ui: &mut Ui, rect: Rect, ei: usize, shift: bool, edits: &mut Vec<(u32, Edit)>, select: &mut Option<u32>) {
        let e = &self.entries[ei];
        let id = e.id;
        let s = self.view_state(id);
        let researched = s.fully_researched();
        let selected = self.selected == Some(id);
        let can_edit = !self.character_view_active();
        let now = esi::now_unix();
        let jobs: Vec<esi::Job> = self.jobs_for(id).into_iter().cloned().collect();
        let running = jobs.iter().any(|j| j.is_running(now));
        let running_as = |acts: &[esi::Activity]| jobs.iter().any(|j| j.is_running(now) && acts.contains(&j.activity));
        // With more than one copy, several kinds can run at once: manufacturing/reactions first,
        // then copying, then ME research, then TE research.
        let motif = if running_as(&[esi::Activity::Manufacturing, esi::Activity::Reaction]) {
            Some(Motif::Cog)
        } else if running_as(&[esi::Activity::Copying]) {
            Some(Motif::Rings)
        } else if running_as(&[esi::Activity::MeResearch]) {
            Some(Motif::Chevrons { clockwise: true })
        } else if running_as(&[esi::Activity::TeResearch]) {
            Some(Motif::Chevrons { clockwise: false })
        } else {
            None
        };
        // (screenshot tests jump ahead so the sweep is mid-card)
        let anim_t = ui.input(|i| i.time) as f32 + if self.test { 2.6 } else { 0.0 };

        let base = ui.scope_id().with(("card", id));
        let card_resp = ui.interact(rect, base, Sense::click());
        let x = rect.left();
        let y = rect.top();
        let star_r = Rect::from_min_size(pos2(x + 8.0, y + 8.0), vec2(24.0, 24.0));
        let sx = x + 116.0;
        let bpo_r = Rect::from_min_size(pos2(sx, y + 50.0), Vec2::splat(SLOT_SIZE));
        let me_r = Rect::from_min_size(pos2(sx + SLOT_SIZE + 8.0, y + 50.0), Vec2::splat(SLOT_SIZE));
        let te_r = Rect::from_min_size(pos2(sx + 2.0 * (SLOT_SIZE + 8.0), y + 50.0), Vec2::splat(SLOT_SIZE));
        let research_ok = e.researchable && s.owned && can_edit;

        let star = ui.interact(star_r, base.with("star"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let bpo = ui
            .interact(bpo_r, base.with("bpo"), Sense::click())
            .on_hover_cursor(if can_edit { CursorIcon::PointingHand } else { CursorIcon::Default })
            .on_hover_text(if !can_edit {
                "Switch to All characters to edit"
            } else if s.owned {
                "Click: mark missing"
            } else {
                "Click: mark owned"
            });
        let (me, te) = if e.researchable {
            let me = ui.interact(me_r, base.with("me"), Sense::click());
            let te = ui.interact(te_r, base.with("te"), Sense::click());
            if research_ok {
                (
                    Some(me.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Click: ME +1 · Shift-click: −1")),
                    Some(te.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Click: TE +2 · Shift-click: −2")),
                )
            } else {
                (Some(me), Some(te))
            }
        } else {
            (None, None)
        };

        if star.clicked() {
            edits.push((id, Edit::Fav(!s.fav)));
        }
        if bpo.clicked() && can_edit {
            edits.push((id, Edit::Owned(!s.owned)));
        }
        if research_ok {
            if me.as_ref().is_some_and(|r| r.clicked()) {
                let v = if shift { s.me.saturating_sub(1) } else { (s.me + 1).min(ME_MAX) };
                edits.push((id, Edit::Me(v)));
            }
            if te.as_ref().is_some_and(|r| r.clicked()) {
                let v = if shift { s.te.saturating_sub(2) } else { (s.te + 2).min(TE_MAX) };
                edits.push((id, Edit::Te(v)));
            }
        }
        let any_click = card_resp.clicked()
            || star.clicked()
            || bpo.clicked()
            || me.as_ref().is_some_and(|r| r.clicked())
            || te.as_ref().is_some_and(|r| r.clicked());
        if any_click || card_resp.secondary_clicked() {
            *select = Some(id);
        }

        // ---- paint
        let mut p = ui.painter_at(rect.expand(8.0));
        if s.ignored {
            p.multiply_opacity(0.35);
        }
        let hovered = card_resp.hovered() || star.hovered() || bpo.hovered();
        let border = if selected {
            SELECT
        } else if researched {
            GOLD
        } else if s.owned {
            pale_gold_a(if hovered { 170 } else { 110 })
        } else if hovered {
            Color32::from_rgb(0x4a, 0x44, 0x3e)
        } else {
            BORDER
        };
        shape_fill(&p, rect, 10.0, CUT, if s.owned { CARD_OWNED } else { CHARCOAL });
        if running && animations() {
            paint_sweep(&ui.painter_at(rect.shrink(1.0)), rect, anim_t);
            self.animating = true;
        }
        if let Some(m) = motif {
            let mut mp = ui.painter_at(rect.shrink(1.0));
            if s.ignored {
                mp.multiply_opacity(0.35);
            }
            paint_motif(&mp, rect, m, if animations() { anim_t } else { 0.0 });
        }
        shape_stroke(&p, rect, 10.0, CUT, Stroke::new(if selected || researched { 2.0 } else { 1.2 }, border));

        // header
        p.text(star_r.center(), Align2::CENTER_CENTER, if s.fav { "★" } else { "☆" }, font(17.0), if s.fav { GOLD } else { MUTED });
        let name_w = rect.width() - 50.0;
        let name = elide(&p, e.short_name(), font_bold(15.0), name_w);
        p.text(pos2(x + 36.0, y + 20.0), Align2::LEFT_CENTER, name, font_bold(15.0), TEXT);

        // image
        let img_r = Rect::from_min_size(pos2(x + 12.0, y + 44.0), Vec2::splat(92.0));
        let tex = self.icons.get(e).map(|t| t.id());
        if let Some(tex) = tex {
            p.image(tex, img_r, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
        } else {
            shape_fill(&p, img_r, 8.0, 8.0, Color32::from_black_alpha(60));
            let initials: String = e.short_name().split_whitespace().take(2).filter_map(|w| w.chars().next()).collect();
            p.text(img_r.center(), Align2::CENTER_CENTER, initials.to_uppercase(), font_bold(14.0), MUTED);
        }

        // slots
        Self::slot(&p, bpo_r, "BPO", if s.owned { "✓" } else { "—" }, s.owned, false, None, (s.qty > 1).then(|| s.qty.to_string()));
        if e.researchable {
            // While research is running, the slot shows "from → to" and the bar shows job progress.
            let research = |act: esi::Activity, cur: u8| {
                jobs.iter().find(|j| j.activity == act).map(|j| {
                    let from = j.from_level.unwrap_or(cur);
                    let to = j.to_level().unwrap_or(from);
                    (format!("{from}→{to}"), j.progress(now))
                })
            };
            match research(esi::Activity::MeResearch, s.me) {
                Some((txt, prog)) => Self::slot(&p, me_r, "ME", &txt, true, false, Some(prog), None),
                None => Self::slot(&p, me_r, "ME", &s.me.to_string(), s.owned && s.me > 0, s.owned && s.me >= ME_MAX,
                    Some(if s.owned { s.me as f32 / ME_MAX as f32 } else { 0.0 }), None),
            }
            match research(esi::Activity::TeResearch, s.te) {
                Some((txt, prog)) => Self::slot(&p, te_r, "TE", &txt, true, false, Some(prog), None),
                None => Self::slot(&p, te_r, "TE", &s.te.to_string(), s.owned && s.te > 0, s.owned && s.te >= TE_MAX,
                    Some(if s.owned { s.te as f32 / TE_MAX as f32 } else { 0.0 }), None),
            }
        }
        let info_w = rect.right() - sx - 12.0;
        p.text(pos2(sx, y + 118.0), Align2::LEFT_CENTER, elide(&p, &e.group, font(11.5), info_w), font(11.5), MUTED);
        if let Some(j) = jobs.first() {
            // Industry status replaces the tech line while a job is on.
            let (txt, col) = if j.is_ready(now) {
                (format!("{} ready to deliver", j.activity.label()), GOLD)
            } else if j.status == "paused" {
                (format!("{} paused", j.activity.label()), MUTED)
            } else {
                (format!("{} · {}", j.activity.label(), esi::format_remaining(j.end - now)), GOLD_PALE)
            };
            let txt = if jobs.len() > 1 { format!("{txt}  +{}", jobs.len() - 1) } else { txt };
            p.text(pos2(sx, y + 134.0), Align2::LEFT_CENTER, elide(&p, &txt, font_bold(11.5), info_w), font_bold(11.5), col);
        } else {
            let tech = if e.market { e.tech.clone() } else { format!("{}  ·  not on market", e.tech) };
            p.text(pos2(sx, y + 134.0), Align2::LEFT_CENTER, tech, font(11.5), MUTED);
        }

        // footer
        let fy = rect.bottom() - 21.0;
        p.rect_filled(Rect::from_min_size(pos2(x + 12.0, rect.bottom() - 40.0), vec2(rect.width() - 24.0, 1.0)), 0,
            Color32::from_white_alpha(18));
        let (text, color) = if s.ignored {
            ("Ignored", MUTED)
        } else if researched {
            ("★ Fully researched", GOLD)
        } else if s.owned {
            ("✓ Owned", GOLD_PALE)
        } else {
            ("✗ Missing", MISSING)
        };
        p.text(pos2(rect.right() - 12.0, fy), Align2::RIGHT_CENTER, text, font_bold(12.5), color);
        let kind = if e.tab == "Other" { e.category.clone() } else { e.tab.trim_end_matches('s').to_string() };
        let k = p.text(pos2(x + 12.0, fy), Align2::LEFT_CENTER, kind, font(11.5), MUTED);
        let mut fx = k.right() + 12.0;
        if s.synced {
            fx = p.text(pos2(fx, fy), Align2::LEFT_CENTER, "• EVE", font(11.5), MUTED).right() + 10.0;
        }
        if !s.notes.is_empty() {
            p.text(pos2(fx, fy), Align2::LEFT_CENTER, "• note", font(11.5), MUTED);
        }

        // context menu
        let researchable = e.researchable;
        let name_for_copy = e.name.clone();
        card_resp.context_menu(|ui| {
            let mut push = |ui: &mut Ui, label: &str, edit: Edit| {
                if ui.button(label).clicked() {
                    edits.push((id, edit));
                    ui.close();
                }
            };
            if can_edit {
                push(ui, if s.owned { "Mark missing" } else { "Mark owned" }, Edit::Owned(!s.owned));
                push(ui, "Add another copy (qty +1)", Edit::Qty(s.qty + 1));
                if s.qty > 1 {
                    push(ui, "Remove a copy (qty −1)", Edit::Qty(s.qty - 1));
                }
                if s.owned && researchable {
                    push(ui, "Set fully researched (ME 10 / TE 20)", Edit::MaxResearch);
                    push(ui, "Reset research", Edit::ResetResearch);
                }
                ui.separator();
            }
            push(ui, if s.fav { "Unfavourite" } else { "Favourite" }, Edit::Fav(!s.fav));
            push(ui, if s.ignored { "Un-ignore" } else { "Ignore (not part of my collection)" }, Edit::Ignored(!s.ignored));
            ui.separator();
            if ui.button("Copy name").clicked() {
                ui.ctx().copy_text(name_for_copy.clone());
                ui.close();
            }
        });
    }

    // ------------------------------------------------------------------ UI: detail panel
    fn detail(&mut self, ui: &mut Ui) {
        let Some(e) = self.selected.and_then(|id| self.entry_by_id(id)).cloned() else {
            ui.add_space(40.0);
            ui.label(RichText::new("Select a blueprint").font(font_bold(17.0)));
            ui.label(RichText::new("Click a card to edit it here.").color(MUTED));
            return;
        };
        let s = self.view_state(e.id);
        let can_edit = !self.character_view_active();
        if self.notes.0 != e.id {
            self.notes = (e.id, s.notes.clone());
        }
        ui.add_space(10.0);
        ui.vertical_centered(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(128.0), Sense::hover());
            if let Some(t) = self.icons.get(&e) {
                ui.painter().image(t.id(), r, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
            } else {
                shape_fill(ui.painter(), r, 10.0, CUT, Color32::from_black_alpha(60));
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new(&e.name).font(font_bold(17.0)));
        let info = format!(
            "Makes: {}\n{} › {}\n{} · {}\nType ID {}",
            e.product_name,
            e.category,
            if e.section == e.group { e.group.clone() } else { format!("{} › {}", e.section, e.group) },
            e.tech,
            if e.market { "Market listed" } else { "Not on market" },
            e.id
        );
        ui.label(RichText::new(info).color(MUTED));
        ui.add_space(10.0);

        let list: Vec<SyncedOriginal> = self
            .details
            .get(&e.id)
            .filter(|_| s.synced)
            .map(|l| {
                l.iter().filter(|d| self.f.chars.as_ref().is_none_or(|c| c.contains(&d.character))).cloned().collect()
            })
            .unwrap_or_default();
        let jobs: Vec<esi::Job> = self.jobs_for(e.id).into_iter().cloned().collect();
        if !jobs.is_empty() {
            let now = esi::now_unix();
            ui.label(RichText::new("In industry").font(font_bold(14.0)));
            egui::Frame::new().fill(GROUND).corner_radius(frame_radius(6)).inner_margin(8).show(ui, |ui| {
                ui.set_width(ui.available_width());
                for j in &jobs {
                    let levels = match (j.activity, j.from_level, j.to_level()) {
                        (esi::Activity::MeResearch | esi::Activity::TeResearch, Some(f), Some(t)) => format!(" {f} → {t}"),
                        (esi::Activity::MeResearch | esi::Activity::TeResearch, _, _) => format!(" +{} levels", j.runs),
                        (_, _, _) => format!(" ×{}", j.runs),
                    };
                    ui.label(RichText::new(format!("{}{levels}", j.activity.label())).color(GOLD_PALE));
                    let when = if j.is_ready(now) {
                        "Ready to deliver".to_string()
                    } else if j.status == "paused" {
                        "Paused".to_string()
                    } else {
                        format!("{} left", esi::format_remaining(j.end - now))
                    };
                    ui.label(RichText::new(format!("{} · {when}", j.character)).color(MUTED).font(font(11.5)));
                    ui.add(egui::ProgressBar::new(j.progress(now)).fill(if j.is_ready(now) { GOLD } else { GOLD_PALE }).desired_height(4.0));
                    ui.add_space(4.0);
                }
            });
            ui.add_space(8.0);
        }
        if !list.is_empty() {
            let total: u32 = list.iter().map(|d| d.count).sum();
            ui.label(RichText::new(format!("In EVE: {total} original{}", if total == 1 { "" } else { "s" })).font(font_bold(14.0)));
            egui::Frame::new().fill(GROUND).corner_radius(frame_radius(6)).inner_margin(8).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::Grid::new("originals").num_columns(3).spacing([10.0, 4.0]).show(ui, |ui| {
                    for (i, d) in list.iter().enumerate() {
                        let best = i == 0;
                        let c = if best { GOLD_PALE } else { TEXT };
                        ui.label(RichText::new(&d.character).color(c));
                        ui.label(RichText::new(format!("ME {} / TE {}", d.me, d.te)).color(c));
                        ui.label(RichText::new(if d.count > 1 { format!("×{}", d.count) } else { String::new() }).color(MUTED));
                        ui.end_row();
                    }
                });
            });
            ui.label(RichText::new("The card shows the best-researched one. Changes below are replaced on the next sync.").color(MUTED).font(font(11.5)));
            ui.add_space(8.0);
        }
        if !can_edit {
            ui.label(RichText::new("Showing selected characters only. Switch to All characters to edit ownership and research.").color(MUTED).font(font(11.5)));
            ui.add_space(4.0);
        }
        ui.add_enabled_ui(can_edit, |ui| self.ownership_controls(ui, &e, &s));
        ui.add_space(4.0);
        let mut fav = s.fav;
        if ui.checkbox(&mut fav, "Favourite").changed() {
            self.coll.edit(e.id, Edit::Fav(fav));
        }
        let mut ignored = s.ignored;
        if ui.checkbox(&mut ignored, "Ignore (exclude from collection)").changed() {
            self.coll.edit(e.id, Edit::Ignored(ignored));
        }
        ui.add_space(8.0);
        if notes_header(ui, self.notes_open, !self.notes.1.trim().is_empty()).clicked() {
            self.notes_open = !self.notes_open;
        }
        if self.notes_open {
            let resp = ui.add(
                egui::TextEdit::multiline(&mut self.notes.1)
                    .hint_text("Where it is, what you paid, plans…")
                    .desired_width(f32::INFINITY)
                    .desired_rows(8),
            );
            if resp.changed() {
                self.coll.edit(e.id, Edit::Notes(self.notes.1.clone()));
            }
        }
        ui.add_space(8.0);
    }

    /// The inspector's pinned footer: Start a plan, and the saved plans that use this blueprint.
    fn planner_footer(&mut self, ui: &mut Ui, sh: &mut Shared, bp: u32) {
        ui.label(RichText::new("INDUSTRY PLANNER").font(font_bold(11.0)).color(MUTED));
        ui.add_space(4.0);
        let has_recipe = sh.recipes.for_blueprint(bp).is_some();
        if start_plan_button(ui, has_recipe).clicked() {
            sh.requests.push(Request::StartPlan(bp));
        }
        if !has_recipe {
            ui.add_space(2.0);
            ui.label(RichText::new("Needs a game data update: no recipe found for this blueprint.").color(MUTED).font(font(11.5)));
        }
        let plans = sh.plans.clone();
        let Some(list) = plans.by_blueprint.get(&bp).filter(|l| !l.is_empty()) else { return };
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("OPEN IN PLANNER").font(font_bold(11.0)).color(MUTED));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let n = list.len();
                ui.label(RichText::new(format!("{n} plan{}", if n == 1 { "" } else { "s" })).font(font(11.0)).color(MUTED));
            });
        });
        ui.add_space(2.0);
        // Four rows show; more scroll.
        let rows = list.len().min(4) as f32;
        let rows_h = rows * PLAN_ROW_H + (rows - 1.0) * PLAN_ROW_GAP;
        // A solid scroll bar takes its own strip, so it never covers the chevrons.
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        egui::ScrollArea::vertical().id_salt("plan_refs").min_scrolled_height(rows_h).max_height(rows_h).auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = PLAN_ROW_GAP;
            for r in list {
                if plan_row(ui, r, self.test).clicked() {
                    sh.requests.push(Request::OpenPlan(r.id));
                }
            }
        });
    }

    fn ownership_controls(&mut self, ui: &mut Ui, e: &Entry, s: &State) {
        let mut owned = s.owned;
        if ui.checkbox(&mut owned, "Owned").changed() {
            self.coll.edit(e.id, Edit::Owned(owned));
        }
        let research = s.owned && e.researchable;
        egui::Grid::new("detail_grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label("Quantity");
            if let Some(v) = stepper(ui, s.qty as i32, 0, 999, 1, true) {
                self.coll.edit(e.id, Edit::Qty(v as u32));
            }
            ui.end_row();
            ui.label("Material Eff.");
            if let Some(v) = stepper(ui, s.me as i32, 0, ME_MAX as i32, 1, research) {
                self.coll.edit(e.id, Edit::Me(v as u8));
            }
            ui.end_row();
            ui.label("Time Eff.");
            if let Some(v) = stepper(ui, s.te as i32, 0, TE_MAX as i32, 2, research) {
                self.coll.edit(e.id, Edit::Te(v as u8));
            }
            ui.end_row();
        });
        ui.add_space(4.0);
        if ui
            .add_enabled(e.researchable, egui::Button::new("Max research (ME 10 / TE 20)").min_size(vec2(ui.available_width(), 30.0)))
            .clicked()
        {
            self.coll.edit(e.id, Edit::MaxResearch);
        }
    }

    // ------------------------------------------------------------------ dialogs
    fn draw_dialogs(&mut self, ctx: &egui::Context) {
        let mut close = false;
        match &self.dialog {
            Dialog::None => {}
            Dialog::Message { title, body } => {
                let r = egui::Modal::new(egui::Id::unique("coll_msg")).show(ctx, |ui| {
                    ui.set_width(420.0);
                    ui.label(RichText::new(title).font(font_bold(16.0)));
                    ui.add_space(6.0);
                    ui.label(body);
                    ui.add_space(10.0);
                    ui.button("OK").clicked()
                });
                close = r.inner || r.should_close();
            }
            Dialog::ConfirmRestore(path) => {
                let path = path.clone();
                let mut answer = None;
                egui::Modal::new(egui::Id::unique("restore")).show(ctx, |ui| {
                    ui.set_width(420.0);
                    ui.label(RichText::new("Restore collection?").font(font_bold(16.0)));
                    ui.add_space(6.0);
                    ui.label(format!("Replace your current collection with\n{}?", path.display()));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("Replace").clicked() {
                            answer = Some(true);
                        }
                        if ui.button("Cancel").clicked() {
                            answer = Some(false);
                        }
                    });
                });
                if let Some(yes) = answer {
                    close = true;
                    if yes {
                        let parsed = std::fs::read_to_string(&path)
                            .map_err(|e| e.to_string())
                            .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()));
                        match parsed {
                            Ok(states) => {
                                self.coll.replace_all(states);
                                self.refilter_if_needed(true);
                            }
                            Err(e) => {
                                self.dialog = Dialog::Message { title: "Not a valid backup".into(), body: e };
                                return;
                            }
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

impl Tool for CollectionTool {
    fn id(&self) -> &'static str {
        "collection"
    }

    fn name(&self) -> &'static str {
        "Blueprint Collection"
    }

    fn tagline(&self) -> &'static str {
        "Track every BPO you own, research and jobs"
    }

    fn icon(&self) -> Icon {
        Icon::Blueprint
    }

    fn tick(&mut self, sh: &mut Shared) {
        self.icons.poll(&sh.ctx);
        if self.seen_rev != sh.rev {
            self.seen_rev = sh.rev;
            let entries_changed = !Arc::ptr_eq(&self.entries, &sh.entries);
            self.entries = sh.entries.clone();
            self.accounts = sh.accounts.clone();
            self.details = sh.details.clone();
            self.jobs = sh.jobs.clone();
            // A removed character can't stay in the character filter.
            let names: BTreeSet<&str> = self.accounts.iter().map(|a| a.name.as_str()).collect();
            if self.f.chars.as_ref().is_some_and(|c| c.iter().any(|n| !names.contains(n.as_str()))) {
                self.f.chars = None;
            }
            if entries_changed {
                self.refresh_options();
            }
            self.refilter_if_needed(true);
        }
        if self.published_rev != Some(self.coll.revision) {
            self.published_rev = Some(self.coll.revision);
            sh.collection = Arc::new(Self::view(&self.coll));
        }
        self.coll.save_if_due();
        if self.coll.has_unsaved() {
            sh.ctx.request_repaint_after(std::time::Duration::from_millis(450));
        }
    }

    fn ui(&mut self, ui: &mut Ui, sh: &mut Shared) {
        let ctx = ui.ctx().clone();
        if matches!(self.dialog, Dialog::None) {
            let (esc, mouse_back) = ctx.input(|i| {
                (i.key_pressed(egui::Key::Escape), i.pointer.button_pressed(egui::PointerButton::Extra1))
            });
            if self.f.inside.is_some() && (esc || mouse_back) {
                self.leave_group();
            } else if mouse_back {
                sh.requests.push(Request::Home); // at the top level, the mouse back button goes to the hub
            }
        }
        self.refilter_if_needed(false);

        egui::Panel::right("detail")
            .exact_size(300.0)
            .frame(egui::Frame::new().fill(CHARCOAL).stroke(Stroke::new(1.0, BORDER)))
            .show(ui, |ui| {
                // Pinned footer first, so the details scroll in the space above it.
                if let Some(bp) = self.selected.filter(|id| self.entry_by_id(*id).is_some()) {
                    // Sized to last frame's content (a bottom panel doesn't grow to fit by itself).
                    let foot = egui::Panel::bottom("detail_planner")
                        .resizable(false)
                        .show_separator_line(false)
                        .exact_size(self.footer_h + 22.0)
                        .frame(egui::Frame::new().fill(FOOTER_BG).inner_margin(egui::Margin { left: 14, right: 14, top: 10, bottom: 12 }))
                        .show(ui, |ui| ui.scope(|ui| self.planner_footer(ui, sh, bp)).response.rect.height());
                    if (foot.inner - self.footer_h).abs() > 0.5 {
                        self.footer_h = foot.inner;
                        ui.ctx().request_repaint();
                    }
                    let r = foot.response.rect;
                    ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, BORDER));
                }
                egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 8)).show(ui, |ui| {
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.detail(ui));
                });
            });
        egui::CentralPanel::default_margins()
            .frame(egui::Frame::new().fill(GROUND).inner_margin(egui::Margin { left: 16, right: 8, top: 6, bottom: 0 }))
            .show(ui, |ui| {
                sh.update_banner(ui);
                self.header_area(ui, sh);
                self.grid(ui);
            });
    }

    fn menu(&mut self, ui: &mut Ui, _sh: &mut Shared) {
        self.tool_menu(ui);
    }

    fn summary(&self, sh: &Shared) -> Summary {
        if sh.entries.is_empty() {
            return Summary { dial: None, lines: vec![vec![("No game data yet".into(), Tone::Muted)]], feature: None };
        }
        let (counted, owned, full) = Self::hub_stats(&sh.entries, &self.coll);
        let frac = |n: usize| if counted > 0 { n as f32 / counted as f32 } else { 0.0 };
        let now = esi::now_unix();
        let running = sh.jobs.iter().filter(|j| j.is_running(now)).count();
        let ready = sh.jobs.iter().filter(|j| j.is_ready(now)).count();
        let mut lines = vec![
            vec![(fmt_thousands(owned), Tone::Bold), (format!(" / {} owned", fmt_thousands(counted)), Tone::Muted)],
            vec![(format!("{} fully researched", fmt_thousands(full)), Tone::Gold)],
        ];
        if running + ready > 0 {
            let mut l = vec![(format!("{running} job{}", if running == 1 { "" } else { "s" }), Tone::Pale)];
            if ready > 0 {
                l.push((format!(" · {ready} ready"), Tone::Muted));
            }
            lines.push(l);
        }
        Summary { dial: Some((frac(owned), frac(full))), lines, feature: None }
    }

    fn apply_sync(&mut self, r: &SyncResult) -> Option<String> {
        let keep: std::collections::HashSet<u32> = r.in_jobs_unlisted.iter().copied().collect();
        let (added, changed, removed) = self.coll.apply_sync(&r.owned, &keep);
        self.coll.save();
        self.refilter_if_needed(true);
        let mut parts = vec![format!("{added} new"), format!("{changed} updated")];
        if removed > 0 {
            parts.push(format!("{removed} no longer owned"));
        }
        Some(parts.join(", "))
    }

    fn modal_open(&self) -> bool {
        !matches!(self.dialog, Dialog::None)
    }

    fn store_settings(&self, s: &mut Settings) {
        s.set("collapsed", self.collapsed.iter().collect::<Vec<_>>());
        s.set("open_groups", self.open_groups);
    }

    fn settings_changed(&mut self) -> bool {
        std::mem::take(&mut self.settings_dirty)
    }

    fn save(&mut self) {
        self.coll.save();
    }

    fn dialogs(&mut self, ctx: &egui::Context, _sh: &mut Shared) {
        self.draw_dialogs(ctx);
    }
}

/// 4210 → "4,210".
fn fmt_thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u32, tech: &str, market: bool) -> Entry {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": format!("BP {id}"), "product_id": id + 1000, "tech": tech, "market": market,
        }))
        .unwrap()
    }

    #[test]
    fn hub_stats_follow_the_fixed_rules() {
        let dir = std::env::temp_dir().join(format!("tetherworks-hub-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::remove_file(dir.join("c.json"));
        let mut c = Collection::load(dir.join("c.json"));
        let entries = vec![
            entry(1, "Tech I", true),     // counted, owned + fully researched
            entry(2, "Tech I", true),     // counted, missing
            entry(3, "Tech II", true),    // unobtainable and missing: left out
            entry(4, "Faction", true),    // unobtainable but owned: counted
            entry(5, "Tech I", false),    // not on the market: left out, even if owned
            entry(6, "Tech I", true),     // ignored: left out
        ];
        c.edit(1, Edit::MaxResearch);
        c.edit(4, Edit::Owned(true));
        c.edit(5, Edit::Owned(true));
        c.edit(6, Edit::Ignored(true));
        assert_eq!(CollectionTool::hub_stats(&entries, &c), (3, 2, 1));
    }

    #[test]
    fn shares_favourites_and_originals() {
        let dir = std::env::temp_dir().join(format!("tetherworks-view-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::remove_file(dir.join("c.json"));
        let mut c = Collection::load(dir.join("c.json"));
        c.edit(1, Edit::Owned(true));
        c.edit(1, Edit::Me(8));
        c.edit(2, Edit::Fav(true));
        let v = CollectionTool::view(&c);
        assert_eq!(v.originals.get(&1), Some(&(8, 0)));
        assert!(!v.originals.contains_key(&2), "a favourite isn't owned");
        assert_eq!(v.favourites.iter().copied().collect::<Vec<_>>(), vec![2]);
    }

    #[test]
    fn thousands() {
        assert_eq!(fmt_thousands(0), "0");
        assert_eq!(fmt_thousands(999), "999");
        assert_eq!(fmt_thousands(4210), "4,210");
        assert_eq!(fmt_thousands(1234567), "1,234,567");
    }
}

// ---------------------------------------------------------------------- inspector: notes + planner footer
const FOOTER_BG: Color32 = Color32::from_rgb(0x1f, 0x1d, 0x1c);
const PLAN_ROW_H: f32 = 32.0;
const PLAN_ROW_GAP: f32 = 4.0;
/// Border of the Final tag.
const FINAL_TAG: Color32 = Color32::from_rgb(0x6b, 0x54, 0x20);

/// "▸ Notes" header; a gold "● has notes" marker when collapsed and there's something in it.
fn notes_header(ui: &mut Ui, open: bool, has_notes: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let p = ui.painter();
    let c = if resp.hovered() { GOLD_PALE } else { TEXT };
    let a = pos2(r.left() + 5.0, r.center().y);
    let tri = if open {
        vec![a + vec2(-4.0, -2.5), a + vec2(4.0, -2.5), a + vec2(0.0, 3.0)]
    } else {
        vec![a + vec2(-2.5, -4.0), a + vec2(3.0, 0.0), a + vec2(-2.5, 4.0)]
    };
    p.add(egui::Shape::convex_polygon(tri, if resp.hovered() { GOLD_PALE } else { MUTED }, Stroke::NONE));
    p.text(pos2(r.left() + 16.0, r.center().y), Align2::LEFT_CENTER, "Notes", font(13.0), c);
    if has_notes && !open {
        let g = p.layout_no_wrap("has notes".into(), font(11.0), GOLD_PALE);
        let x = r.right() - g.size().x;
        p.circle_filled(pos2(x - 8.0, r.center().y), 2.5, GOLD_PALE);
        p.galley(pos2(x, r.center().y - g.size().y / 2.0), g, GOLD_PALE);
    }
    resp
}

/// Full-width gold "+ Start a plan" button (greyed out without a recipe).
fn start_plan_button(ui: &mut Ui, enabled: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), if enabled { Sense::click() } else { Sense::hover() });
    let fill = match (enabled, resp.hovered()) {
        (false, _) => SLOT_BORDER,
        (true, true) => GOLD_PALE,
        (true, false) => GOLD,
    };
    shape_fill(ui.painter(), r, 6.0, CUT_SMALL, fill);
    let (text, color) = if enabled { ("+  Start a plan", GROUND) } else { ("Start a plan", MUTED) };
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, font_bold(13.5), color);
    if enabled { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp }
}

/// One "Open in planner" row: Final/Stage tag, the plan's name (fades out if too long, and slides
/// across on hover), and a chevron.
fn plan_row(ui: &mut Ui, plan: &PlanRef, test: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), PLAN_ROW_H), Sense::click());
    let hovered = resp.hovered();
    let bg = if hovered { SLOT_LIT } else { SLOT };
    let p = ui.painter();
    shape(p, r, 4.0, 5.0, bg, Stroke::new(1.0, if hovered { GOLD_PALE } else { SLOT_BORDER }));
    // tag
    let (tag, tag_c, tag_b) = if plan.final_product { ("Final", GOLD_PALE, FINAL_TAG) } else { ("Stage", MUTED, Color32::from_rgb(0x4a, 0x44, 0x3e)) };
    let g = p.layout_no_wrap(tag.into(), font(10.5), tag_c);
    let tr = Rect::from_min_size(pos2(r.left() + 8.0, r.center().y - 8.0), vec2(40.0, 16.0)); // same width for both, so names line up
    p.rect_stroke(tr, 2.0, Stroke::new(1.0, tag_b), egui::StrokeKind::Inside);
    p.galley(tr.center() - g.size() / 2.0, g, tag_c);
    // chevron
    p.text(pos2(r.right() - 10.0, r.center().y), Align2::RIGHT_CENTER, "›", font_bold(15.0), GOLD_PALE);
    // name
    let area = Rect::from_min_max(pos2(tr.right() + 8.0, r.top()), pos2(r.right() - 22.0, r.bottom()));
    let over = marquee(ui, p, area, &plan.name, font(12.5), TEXT, bg, hovered, resp.id, test);
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    // With animations off, the whole name shows as a tooltip instead.
    if over && !animations() { resp.on_hover_text(&plan.name) } else { resp }
}
