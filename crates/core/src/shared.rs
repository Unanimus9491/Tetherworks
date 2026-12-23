//! State every tool can see: game data, EVE characters and their synced blueprints and jobs,
//! settings, and the update check. The shell owns it and hands it to the tools each frame.

use super::esi::{self, Account, Job, SyncedCopy, SyncedOriginal};
use super::gamedata::{self, Entry};
use super::recipes::Recipes;
use super::settings::Settings;
use super::theme::*;
use super::updater::{self, UpdateInfo};
use eframe::egui::{self, Align, Layout, RichText, Stroke, Ui};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

/// Something a tool (or a shared widget) asks the shell to do.
pub enum Request {
    /// Go back to the hub.
    Home,
    /// Show a release's notes.
    ReleaseNotes(String, String),
    /// Save everything now (an update is about to install).
    SaveAll,
    /// Switch to another tool, by its ID (e.g. "collection").
    OpenTool(&'static str),
    /// Download and rebuild the game data (File › Download / update game data).
    BuildGameData,
    /// Open the Industry Planner on a new plan for this blueprint.
    StartPlan(u32),
    /// Open the Industry Planner on this saved plan.
    OpenPlan(u64),
    /// Open the PI tool's "Plan with PI" dialog for this PI product, sized to make `qty`.
    PlanWithPi { product: u32, qty: u64 },
}

impl Request {
    /// The tool a hand-off request is for: the shell opens it and passes the request on
    /// ([`crate::tool::Tool::receive`]).
    pub fn target(&self) -> Option<&'static str> {
        match self {
            Request::StartPlan(_) | Request::OpenPlan(_) => Some("industry"),
            Request::PlanWithPi { .. } => Some("pi"),
            _ => None,
        }
    }
}

/// What Blueprint Collection shares with the other tools, so they can use it without depending on
/// that tool. Published by the collection whenever it changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CollectionView {
    /// Blueprints starred as favourites.
    pub favourites: BTreeSet<u32>,
    /// Originals you own (ticked by hand or synced): blueprint type → (ME, TE).
    pub originals: HashMap<u32, (u8, u8)>,
}

/// A saved plan that uses a blueprint, as listed in Blueprint Collection's inspector.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanRef {
    pub id: u64,
    pub name: String,
    /// The blueprint makes the plan's final product (otherwise it makes a built stage).
    pub final_product: bool,
    /// Unix time of the plan's last change.
    pub edited: i64,
}

/// What Industry Planner shares with the other tools: which saved plans use each blueprint.
/// Published by the planner whenever its plans (or the recipes) change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlansView {
    /// Blueprint type → plans that build with it: final product first, then most recently edited.
    pub by_blueprint: HashMap<u32, Vec<PlanRef>>,
}

/// The PI tool's plans, as other tools need them (the Industry Planner's "Producing now").
/// Published by the PI tool whenever its plans change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PiPlansView {
    /// PI product → (character ID, plan ID, rate per hour) of every plan that makes it.
    pub by_product: std::collections::BTreeMap<u32, Vec<(u64, u64, u32)>>,
}

#[derive(Default)]
pub struct Updates {
    pub check: Option<updater::Shared>,
    /// The running check was started from the menu, so report "up to date" and errors.
    pub manual: bool,
    pub avail: Option<UpdateInfo>,
    /// "Later" was clicked: hide the banner until the next check.
    pub hidden: bool,
    pub install: Option<updater::Shared>,
    /// The exe renamed itself from this old name at start-up (e.g. "Slipway.exe"): show a one-time
    /// notice on the hub until dismissed.
    pub renamed_from: Option<String>,
}

pub struct Shared {
    pub dir: PathBuf,
    pub ctx: egui::Context,
    /// Game data. Shared behind `Arc` so tools can keep a cheap copy; replace it, don't edit it.
    pub entries: Arc<Vec<Entry>>,
    /// Manufacturing and reaction recipes. Empty until the game data is rebuilt by a version that
    /// saves them (`recipes.json`).
    pub recipes: Arc<Recipes>,
    pub accounts: Arc<Vec<Account>>,
    pub details: Arc<HashMap<u32, Vec<SyncedOriginal>>>,
    /// Favourites and owned originals, from Blueprint Collection.
    pub collection: Arc<CollectionView>,
    /// Which saved plans use each blueprint, from Industry Planner.
    pub plans: Arc<PlansView>,
    /// Blueprint copies from the last sync, by blueprint type.
    pub copies: Arc<HashMap<u32, Vec<SyncedCopy>>>,
    pub jobs: Arc<Vec<Job>>,
    /// Every character's skills from the last sync, by character ID (see `skill_level`).
    pub skills: Arc<HashMap<u64, esi::CharSkills>>,
    /// Every character's active-clone implants from the last sync, by character ID.
    pub implants: Arc<HashMap<u64, Vec<u32>>>,
    /// Every character's skill queue, wallet and assets from the last sync, by character ID.
    pub characters: Arc<HashMap<u64, crate::character::CharInfo>>,
    /// K-space systems and their planets, from the game data (PI Locations).
    pub map: Arc<crate::map::Map>,
    /// The PI tool's plans, by product (see [`PiPlansView`]).
    pub pi_plans: Arc<PiPlansView>,
    /// Every character's PI colonies from the last sync, by character ID.
    pub colonies: Arc<HashMap<u64, Vec<crate::colonies::Colony>>>,
    /// Skill names and IDs from the game data, so tools ask for skills by name.
    pub skill_types: Arc<Vec<gamedata::SkillType>>,
    /// Planetary Interaction game data (schematics, tiers, planet types, building figures).
    pub pi: Arc<crate::pi::PiData>,
    /// Mining dogma from the game data (Fleet Planner): items, their rules and how they combine.
    pub dogma: Arc<crate::dogma::DogmaData>,
    /// Bumped whenever `entries`, `recipes`, `accounts`, `details` or `jobs` change, so tools know to refresh.
    pub rev: u64,
    pub settings: Settings,
    // EVE login + sync
    pub login: Option<esi::Login>,
    pub sync: Option<esi::Sync>,
    pub sync_manual: bool,
    pub sync_status: String,
    /// Longer explanation, shown when hovering the status.
    pub sync_detail: String,
    pub sync_failed: bool,
    /// EVE time of the last successful sync this session, e.g. "21:58".
    pub last_synced: Option<String>,
    pub updates: Updates,
    pub requests: Vec<Request>,
    /// Automated screenshot run (BPO_SCREENSHOT): no network, deterministic animation.
    pub test: bool,
}

impl Shared {
    pub fn new(ctx: egui::Context) -> Self {
        let dir = gamedata::data_dir();
        let entries = gamedata::load_entries(&dir.join("bpos.json")).unwrap_or_default();
        Self {
            entries: Arc::new(entries),
            recipes: Arc::new(Recipes::load(&dir.join("recipes.json")).unwrap_or_default()),
            accounts: Arc::new(esi::load_accounts(&esi::accounts_path(&dir))),
            details: Arc::new(esi::load_details(&esi::details_path(&dir))),
            copies: Arc::new(esi::load_copies(&esi::copies_path(&dir))),
            collection: Arc::new(CollectionView::default()),
            plans: Arc::new(PlansView::default()),
            jobs: Arc::new(esi::load_jobs(&esi::jobs_path(&dir))),
            skills: Arc::new(esi::load_skills(&esi::skills_path(&dir))),
            implants: Arc::new(esi::load_implants(&esi::implants_path(&dir))),
            characters: Arc::new(crate::character::load(&crate::character::info_path(&dir))),
            colonies: Arc::new(crate::colonies::load(&crate::colonies::colonies_path(&dir))),
            map: Arc::new(crate::map::Map::load(&dir)),
            pi_plans: Arc::new(PiPlansView::default()),
            skill_types: Arc::new(gamedata::load_skill_types(&dir)),
            pi: Arc::new(crate::pi::PiData::load(&dir)),
            dogma: Arc::new(crate::dogma::DogmaData::load(&dir)),
            rev: 1,
            settings: Settings::load(&dir),
            dir,
            ctx,
            login: None,
            sync: None,
            sync_manual: false,
            sync_status: String::new(),
            sync_detail: String::new(),
            sync_failed: false,
            last_synced: None,
            updates: Updates::default(),
            requests: Vec::new(),
            test: std::env::var_os("BPO_SCREENSHOT").is_some(),
        }
    }

    pub fn bump(&mut self) {
        self.rev += 1;
    }

    /// A skill's ID from its name ("Command Center Upgrades"), from the game data.
    pub fn skill_id(&self, name: &str) -> Option<u32> {
        skill_id_in(&self.skill_types, name)
    }

    /// The level `character_id` can use right now in the named skill: `Some(0)` if they don't have
    /// it, `None` if their skills haven't synced yet or the game data doesn't know the skill.
    pub fn skill_level(&self, character_id: u64, name: &str) -> Option<u8> {
        level_in(&self.skills, &self.skill_types, character_id, name)
    }

    /// Whether a character's skills have synced (they may need to log in again first).
    pub fn has_skills(&self, character_id: u64) -> bool {
        self.skills.contains_key(&character_id)
    }

    pub fn start_login(&mut self) {
        if self.login.is_none() {
            self.login = Some(esi::start_login(self.ctx.clone()));
        }
    }

    pub fn start_sync(&mut self, manual: bool) {
        if self.sync.is_some() || self.accounts.is_empty() {
            return;
        }
        self.sync = Some(esi::start_sync(self.accounts.to_vec(), crate::colonies::known_names(&self.colonies), (*self.characters).clone(), self.dir.clone(), self.ctx.clone()));
        self.sync_manual = manual;
        self.sync_status = "Syncing with EVE…".into();
        self.sync_detail.clear();
        self.sync_failed = false;
    }

    pub fn check_for_updates(&mut self, manual: bool) {
        if self.updates.check.is_some() || self.updates.install.is_some() {
            return;
        }
        self.updates.check = Some(updater::spawn_check(self.ctx.clone()));
        self.updates.manual = manual;
    }

    pub fn open_data_folder(&self) {
        let cmd = if cfg!(windows) { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        let _ = std::process::Command::new(cmd).arg(&self.dir).spawn();
    }

    /// The gold-edged strip that offers a new version. Drawn at the top of whatever screen is showing.
    /// One-time notice after the exe renamed itself (`updater::rename_legacy_exe`).
    pub fn rename_notice(&mut self, ui: &mut Ui) {
        let Some(old) = self.updates.renamed_from.clone() else { return };
        egui::Frame::new()
            .fill(CHARCOAL)
            .stroke(Stroke::new(1.0, pale_gold_a(140)))
            .corner_radius(frame_radius(8))
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{old} is now {}", updater::ASSET_NAME)).font(font_bold(13.5)).color(GOLD));
                    ui.label(
                        RichText::new("If you pinned it to the taskbar or made a shortcut, re-pin it or make a new one.")
                            .color(MUTED),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Dismiss").clicked() {
                            self.updates.renamed_from = None;
                        }
                    });
                });
            });
        ui.add_space(6.0);
    }

    pub fn update_banner(&mut self, ui: &mut Ui) {
        let Some(info) = self.updates.avail.clone() else { return };
        if self.updates.hidden && self.updates.install.is_none() {
            return;
        }
        egui::Frame::new()
            .fill(CHARCOAL)
            .stroke(Stroke::new(1.0, pale_gold_a(140)))
            .corner_radius(frame_radius(8))
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if let Some(st) = &self.updates.install {
                        let (done, total) = st.lock().map(|g| (g.downloaded, g.total)).unwrap_or_default();
                        ui.spinner();
                        ui.label(RichText::new(format!("Downloading version {}…", info.version)).color(GOLD_PALE));
                        let frac = if total > 0 { done as f32 / total as f32 } else { 0.0 };
                        ui.add(egui::ProgressBar::new(frac).fill(GOLD).desired_width(220.0).desired_height(6.0));
                        ui.label(
                            RichText::new(format!("{:.1} / {:.1} MB", done as f64 / 1e6, total as f64 / 1e6))
                                .color(MUTED),
                        );
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                    } else {
                        ui.label(RichText::new(format!("Version {} is available", info.version)).font(font_bold(13.5)).color(GOLD));
                        ui.label(RichText::new(format!("(you have {})", gamedata::VERSION)).color(MUTED));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Later").clicked() {
                                self.updates.hidden = true;
                            }
                            if ui.button("What's new").clicked() {
                                self.requests.push(Request::ReleaseNotes(info.version.clone(), info.notes.clone()));
                            }
                            let btn = egui::Button::new(RichText::new("Update and restart").color(GROUND).font(font_bold(13.5)))
                                .fill(GOLD);
                            if ui.add(btn).clicked() {
                                self.requests.push(Request::SaveAll);
                                self.updates.install = Some(updater::spawn_install(info.clone(), self.ctx.clone()));
                            }
                        });
                    }
                });
            });
        ui.add_space(6.0);
    }
}

fn skill_id_in(types: &[gamedata::SkillType], name: &str) -> Option<u32> {
    types.iter().find(|t| t.name.eq_ignore_ascii_case(name.trim())).map(|t| t.id)
}

fn level_in(skills: &HashMap<u64, esi::CharSkills>, types: &[gamedata::SkillType], character_id: u64, name: &str) -> Option<u8> {
    let id = skill_id_in(types, name)?;
    Some(skills.get(&character_id)?.levels.get(&id).copied().unwrap_or(0))
}

/// Where a tool's skill levels come from: a character's synced skills, or set by hand for
/// planning. Tools keep one of these and ask `SkillSource::level`; hand changes never alter the
/// saved skills.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SkillSource {
    Character(u64),
    Manual,
}

impl SkillSource {
    /// The character's level for `name`, or `None` when set by hand or not known (use the tool's
    /// own hand-set value then).
    pub fn level(self, sh: &Shared, name: &str) -> Option<u8> {
        match self {
            SkillSource::Character(id) => sh.skill_level(id, name),
            SkillSource::Manual => None,
        }
    }
}

/// The shared "Skills from" picker every tool uses: each character (marked when their skills
/// haven't synced yet), then "Set by hand". Returns true when the choice changed.
pub fn skills_from(ui: &mut Ui, id_salt: &str, sh: &Shared, source: &mut SkillSource) -> bool {
    let label = |src: SkillSource| match src {
        SkillSource::Manual => "Set by hand".to_string(),
        SkillSource::Character(id) => {
            let name = sh.accounts.iter().find(|a| a.character_id == id).map_or("Unknown character", |a| a.name.as_str());
            if sh.has_skills(id) { name.to_string() } else { format!("{name} (log in again for skills)") }
        }
    };
    let before = *source;
    egui::ComboBox::from_id_salt(id_salt).selected_text(label(*source)).show_ui(ui, |ui| {
        for a in sh.accounts.iter() {
            let src = SkillSource::Character(a.character_id);
            ui.selectable_value(source, src, label(src));
        }
        ui.selectable_value(source, SkillSource::Manual, label(SkillSource::Manual));
    });
    *source != before
}

#[cfg(test)]
mod skill_tests {
    use super::*;

    #[test]
    fn looks_up_skills_by_name() {
        let types = vec![
            gamedata::SkillType { id: 2505, name: "Command Center Upgrades".into() },
            gamedata::SkillType { id: 2495, name: "Interplanetary Consolidation".into() },
        ];
        let mut skills = HashMap::new();
        skills.insert(7u64, esi::CharSkills { levels: [(2505, 4)].into_iter().collect(), total_sp: 0 });
        assert_eq!(skill_id_in(&types, " command center upgrades "), Some(2505));
        assert_eq!(level_in(&skills, &types, 7, "Command Center Upgrades"), Some(4));
        assert_eq!(level_in(&skills, &types, 7, "Interplanetary Consolidation"), Some(0), "known skill, not trained");
        assert_eq!(level_in(&skills, &types, 8, "Command Center Upgrades"), None, "character hasn't synced skills");
        assert_eq!(level_in(&skills, &types, 7, "Not A Skill"), None, "game data doesn't know it");
    }
}
