//! The window around the tools: menu bar, the hub, shared dialogs, EVE login and sync,
//! game data updates, app updates, and moving between the hub and a tool.

mod hub;
mod hub_grid;

use tetherworks_core::{changelog, esi};
use tetherworks_core::gamedata::{self as data, Progress};
use tetherworks_core::settings::Settings;
use tetherworks_core::shared::{Request, Shared};
use tetherworks_core::theme::*;
use tetherworks_core::updater;
use tetherworks_core::widgets::*;
use tetherworks_collection::CollectionTool;
use tetherworks_industry::IndustryTool;
use tetherworks_pi::PiTool;
use tetherworks_fleet::FleetTool;
use tetherworks_core::tool::Tool;
use eframe::egui::{self, Align, Layout, RichText, Ui};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Screen {
    Hub,
    Tool(usize),
}

enum Dialog {
    None,
    Preferences,
    FirstRun,
    Message { title: String, body: String },
    About,
    ReleaseNotes(String, String),
    /// Help › What's new: this version's notes, with earlier versions below.
    WhatsNew,
    UpdateFailed(String),
}

/// For automated screenshots: BPO_SCREENSHOT=out.png, plus BPO_TEST_SCREEN=hub to show the hub.
struct TestHook {
    out: PathBuf,
    frame: u32,
    done: Arc<std::sync::atomic::AtomicBool>,
}

pub struct TetherworksApp {
    sh: Shared,
    tools: Vec<Box<dyn Tool>>,
    screen: Screen,
    dialog: Dialog,
    build: Option<Progress>,
    checked_updates: bool,
    started_sync: bool,
    test: Option<TestHook>,
    /// The hub's links (and their site icons, add/edit dialog, drag state).
    hub: hub::HubState,
    /// Data files that couldn't be read at start-up and were copied aside: shown once, after
    /// any other start-up message.
    set_aside: Vec<String>,
}

/// Setting: start on the hub, whatever was open last.
const HUB_ON_START: &str = "hub_on_start";

/// The screen to start on: the tool used last time, or the hub if that's where you were ("hub",
/// or nothing yet), or if "Always open the hub on start" is ticked.
fn start_screen(settings: &Settings, find: impl Fn(&str) -> Option<usize>) -> Screen {
    if settings.get::<bool>(HUB_ON_START).unwrap_or(false) {
        return Screen::Hub;
    }
    settings.get::<String>("last_tool").and_then(|id| find(&id)).map(Screen::Tool).unwrap_or(Screen::Hub)
}

impl TetherworksApp {
    pub fn new(ctx: egui::Context) -> Self {
        let sh = Shared::new(ctx.clone());
        set_animations(sh.settings.get("animations").unwrap_or(true));
        let style = std::env::var("BPO_TEST_STYLE")
            .ok()
            .or_else(|| sh.settings.get::<String>("card_style"))
            .and_then(|k| CardStyle::from_key(&k))
            .unwrap_or(CardStyle::Chamfered);
        set_card_style(&ctx, style);
        let tools: Vec<Box<dyn Tool>> = vec![Box::new(CollectionTool::new(&sh)), Box::new(IndustryTool::new(&sh)), Box::new(PiTool::new(&sh)), Box::new(FleetTool::new(&sh))];
        let dialog = if sh.entries.is_empty() {
            Dialog::FirstRun
        } else if sh.entries.iter().all(|e| e.market_path.is_empty()) {
            // Data built by an older version: no market tree, so groups can't be combined yet.
            Dialog::Message {
                title: "Game data needs a refresh".into(),
                body: "Groups are now combined into broader sections (e.g. all missiles together), \
                       which needs the game data rebuilt once.\n\nUse File › Download / update game data."
                    .into(),
            }
        } else {
            Dialog::None
        };
        let mut screen = start_screen(&sh.settings, |id| tools.iter().position(|t| t.id() == id && tetherworks_core::tool::usable(t.as_ref(), &sh)));
        let mut sh = sh;
        // A copy still called Slipway.exe (or EVE-BPO-Tracker.exe) renames itself to Tetherworks.exe.
        sh.updates.renamed_from = updater::rename_legacy_exe();
        let hub = hub::HubState::new(&mut sh);
        let mut app = Self {
            hub,
            sh,
            tools,
            screen,
            dialog,
            build: None,
            checked_updates: false,
            started_sync: false,
            test: None,
            set_aside: data::take_set_aside(),
        };
        if let Some(out) = std::env::var_os("BPO_SCREENSHOT") {
            // BPO_TEST_SCREEN=hub shows the hub, or a tool's ID (e.g. "industry") opens that tool.
            screen = match std::env::var("BPO_TEST_SCREEN").as_deref() {
                Ok("hub") => Screen::Hub,
                Ok(id) => Screen::Tool(app.tools.iter().position(|t| t.id() == id).unwrap_or(0)),
                Err(_) => Screen::Tool(0),
            };
            app.screen = screen;
            app.dialog = Dialog::None;
            if let Ok(v) = std::env::var("BPO_TEST_UPDATE") {
                app.sh.updates.avail = Some(updater::UpdateInfo { version: v, notes: String::new(), url: String::new(), size: 0 });
            }
            if std::env::var_os("BPO_TEST_ABOUT").is_some() {
                app.dialog = Dialog::About;
            }
            if std::env::var_os("BPO_TEST_WHATSNEW").is_some() {
                app.dialog = Dialog::WhatsNew;
            }
            if std::env::var_os("BPO_TEST_PREFS").is_some() {
                app.dialog = Dialog::Preferences;
            }
            app.test = Some(TestHook { out: out.into(), frame: 0, done: Default::default() });
        }
        app
    }

    fn modal_open(&self) -> bool {
        !matches!(self.dialog, Dialog::None)
            || self.sh.login.is_some()
            || self.build.is_some()
            || matches!(self.screen, Screen::Tool(i) if self.tools[i].modal_open())
    }

    /// Opens tool `i`, unless it's still being built and the developer isn't logged in. Returns
    /// whether it opened.
    fn open_tool(&mut self, i: usize) -> bool {
        if !tetherworks_core::tool::usable(self.tools[i].as_ref(), &self.sh) {
            return false;
        }
        self.screen = Screen::Tool(i);
        self.sh.settings.set("last_tool", self.tools[i].id());
        self.sh.settings.save();
        true
    }

    fn go_home(&mut self) {
        self.screen = Screen::Hub;
        // closing on the hub reopens the hub next time
        self.sh.settings.set("last_tool", "hub");
        self.sh.settings.save();
    }

    fn save_all(&mut self) {
        for t in &mut self.tools {
            t.save();
            t.store_settings(&mut self.sh.settings);
        }
        self.store_own_settings();
        self.sh.settings.save();
    }

    fn store_own_settings(&mut self) {
        self.sh.settings.set("card_style", card_style().key());
        self.sh.settings.set("animations", animations());
    }

    // ------------------------------------------------------------------ game data
    fn start_build(&mut self, zip: Option<PathBuf>) {
        if self.build.is_none() {
            self.build = Some(data::spawn_build(zip, self.sh.ctx.clone()));
        }
    }

    fn poll_build(&mut self) {
        let Some(p) = &self.build else { return };
        let result = p.lock().ok().and_then(|mut g| g.result.take());
        let Some(result) = result else { return };
        self.build = None;
        match result {
            Ok(dataset) => {
                // A build that lost lots of blueprints or recipes (CCP changed the format) keeps the old data.
                let (cur_bps, cur_recipes) = (self.sh.entries.len(), self.sh.recipes.recipes.len());
                if let Err(e) = data::check_new_data(dataset.entries.len(), dataset.recipes.recipes.len(), cur_bps, cur_recipes) {
                    self.dialog = Dialog::Message { title: "Game data not updated".into(), body: e };
                    return;
                }
                let path = self.sh.dir.join("bpos.json");
                if let Ok(json) = serde_json::to_vec(&dataset.entries) {
                    let _ = data::atomic_write(&path, &json);
                }
                let _ = dataset.recipes.save(&self.sh.dir.join("recipes.json"));
                if let Ok(json) = serde_json::to_vec(&dataset.skills) {
                    let _ = data::atomic_write(&self.sh.dir.join(data::SKILL_TYPES_FILE), &json);
                }
                self.sh.skill_types = Arc::new(dataset.skills);
                // PI data: same rule, keep the old if the new looks broken
                let pi_note = match tetherworks_core::pi::check_new(&dataset.pi, &self.sh.pi) {
                    Ok(()) => {
                        if let Ok(json) = serde_json::to_vec(&dataset.pi) {
                            let _ = data::atomic_write(&self.sh.dir.join(tetherworks_core::pi::PI_FILE), &json);
                        }
                        self.sh.pi = Arc::new(dataset.pi);
                        String::new()
                    }
                    Err(e) => format!("\n\n{e}"),
                };
                // the map (PI Locations): same rule
                let map_note = match tetherworks_core::map::check_new(&dataset.map, &self.sh.map) {
                    Ok(()) => {
                        if let Ok(json) = serde_json::to_vec(&dataset.map) {
                            let _ = data::atomic_write(&self.sh.dir.join(tetherworks_core::map::MAP_FILE), &json);
                        }
                        self.sh.map = Arc::new(dataset.map);
                        String::new()
                    }
                    Err(e) => format!("\n\n{e}"),
                };
                // mining dogma (Fleet Planner): same rule
                let dogma_note = match tetherworks_core::dogma::check_new(&dataset.dogma, &self.sh.dogma) {
                    Ok(()) => {
                        if let Ok(json) = serde_json::to_vec(&dataset.dogma) {
                            let _ = data::atomic_write(&self.sh.dir.join(tetherworks_core::dogma::DOGMA_FILE), &json);
                        }
                        self.sh.dogma = Arc::new(dataset.dogma);
                        String::new()
                    }
                    Err(e) => format!("\n\n{e}"),
                };
                let n = dataset.entries.len();
                self.sh.entries = Arc::new(data::load_entries(&path).unwrap_or(dataset.entries));
                self.sh.recipes = Arc::new(dataset.recipes);
                self.sh.bump();
                self.dialog = Dialog::Message { title: "Game data updated".into(), body: format!("Loaded {n} blueprints.{pi_note}{map_note}{dogma_note}") };
            }
            Err(e) => {
                self.dialog = Dialog::Message {
                    title: "Couldn't build the blueprint list".into(),
                    body: format!(
                        "{e}\n\nYou can download the JSONL zip yourself from developers.eveonline.com (Static Data) \
                         and use File › Build from a local SDE zip."
                    ),
                };
            }
        }
    }

    // ------------------------------------------------------------------ EVE login + sync
    fn poll_esi(&mut self) {
        let sh = &mut self.sh;
        let login_result = sh.login.as_ref().and_then(|l| l.state.lock().ok().and_then(|mut g| g.result.take()));
        if let Some(result) = login_result {
            sh.login = None;
            match result {
                Ok(acc) => {
                    let accounts = Arc::make_mut(&mut sh.accounts);
                    accounts.retain(|a| a.character_id != acc.character_id);
                    accounts.push(acc);
                    accounts.sort_by_key(|a| a.name.to_lowercase());
                    esi::save_accounts(&esi::accounts_path(&sh.dir), &sh.accounts);
                    sh.bump();
                    sh.start_sync(true);
                }
                Err(e) => {
                    self.dialog = Dialog::Message { title: "EVE login didn't complete".into(), body: e };
                }
            }
        }
        let sh = &mut self.sh;
        let sync_result = sh.sync.as_ref().and_then(|s| s.result.lock().ok().and_then(|mut g| g.take()));
        let Some(r) = sync_result else { return };
        sh.sync = None;
        // Keep accounts' rotated tokens, but don't resurrect characters removed mid-sync.
        let accounts = Arc::make_mut(&mut sh.accounts);
        for updated in &r.accounts {
            if let Some(a) = accounts.iter_mut().find(|a| a.character_id == updated.character_id) {
                *a = updated.clone();
            }
        }
        esi::save_accounts(&esi::accounts_path(&sh.dir), &sh.accounts);
        // skill queues and worth stand on their own: kept even if something else didn't sync
        if !r.info.is_empty() {
            let info = Arc::make_mut(&mut sh.characters);
            info.extend(r.info.iter().map(|(id, i)| (*id, i.clone())));
            info.retain(|id, _| sh.accounts.iter().any(|a| a.character_id == *id));
            tetherworks_core::character::save(&tetherworks_core::character::info_path(&sh.dir), &sh.characters);
        }
        if r.synced.is_empty() {
            sh.sync_failed = true;
            sh.sync_status = "Sync failed".into();
        } else if r.errors.is_empty() {
            // Only apply when every character synced, so a temporary error can't
            // mark another character's blueprints as missing.
            let changes: Vec<String> = self.tools.iter_mut().filter_map(|t| t.apply_sync(&r)).collect();
            let sh = &mut self.sh;
            esi::save_jobs(&esi::jobs_path(&sh.dir), &r.jobs);
            esi::save_details(&esi::details_path(&sh.dir), &r.details);
            esi::save_copies(&esi::copies_path(&sh.dir), &r.copies);
            // skills: replace the synced characters', keep the rest (e.g. not logged in again yet)
            let skills = Arc::make_mut(&mut sh.skills);
            for (id, s) in &r.skills {
                skills.insert(*id, s.clone());
            }
            skills.retain(|id, _| sh.accounts.iter().any(|a| a.character_id == *id));
            esi::save_skills(&esi::skills_path(&sh.dir), &sh.skills);
            // implants: the same way (characters without the permission keep none)
            let implants = Arc::make_mut(&mut sh.implants);
            for (id, i) in &r.implants {
                implants.insert(*id, i.clone());
            }
            implants.retain(|id, _| sh.accounts.iter().any(|a| a.character_id == *id));
            esi::save_implants(&esi::implants_path(&sh.dir), &sh.implants);
            // PI colonies: the same way
            let colonies = Arc::make_mut(&mut sh.colonies);
            for (id, c) in &r.colonies {
                colonies.insert(*id, c.clone());
            }
            colonies.retain(|id, _| sh.accounts.iter().any(|a| a.character_id == *id));
            tetherworks_core::colonies::save(&tetherworks_core::colonies::colonies_path(&sh.dir), &sh.colonies);
            sh.copies = Arc::new(r.copies.clone());
            sh.jobs = Arc::new(r.jobs.clone());
            sh.details = Arc::new(r.details.clone());
            let now = now_hhmm();
            sh.sync_status = if changes.is_empty() { format!("Synced {now}") } else { format!("Synced {now} · {}", changes.join(" · ")) };
            sh.last_synced = Some(now);
            // characters whose login predates research jobs, or skills and PI: one notice
            let mut again: Vec<String> = r.without_job_scope.iter().chain(&r.without_new_scopes).cloned().collect();
            again.sort();
            again.dedup();
            if !again.is_empty() {
                sh.sync_status += if r.without_job_scope.is_empty() { " · log in again for skills & PI" } else { " · log in again for research, skills & PI" };
                sh.sync_detail = format!(
                    "To read skills, Planetary Interaction and research jobs, log these characters in again \
                     (Characters › Log in with EVE): {}",
                    again.join(", ")
                );
            }
        } else {
            sh.sync_failed = true;
            sh.sync_status = "Sync incomplete, nothing changed".into();
        }
        let sh = &mut self.sh;
        if r.busy.is_some() {
            sh.sync_status = "EVE's API is busy, nothing changed".into();
        }
        sh.bump();
        if !r.errors.is_empty() && (sh.sync_manual || sh.accounts.iter().any(|a| a.needs_login)) {
            self.dialog = Dialog::Message { title: "EVE sync problems".into(), body: r.errors.join("\n") };
        } else if !r.errors.is_empty() {
            sh.sync_detail = r.errors.join("\n");
        }
    }

    // ------------------------------------------------------------------ updates
    fn poll_updates(&mut self) {
        let checked = self.sh.updates.check.as_ref().and_then(|s| s.lock().ok().and_then(|mut g| g.check.take()));
        if let Some(result) = checked {
            self.sh.updates.check = None;
            match result {
                Ok(Some(info)) => {
                    self.sh.updates.avail = Some(info);
                    self.sh.updates.hidden = false;
                }
                Ok(None) if self.sh.updates.manual => {
                    self.dialog = Dialog::Message {
                        title: "You're up to date".into(),
                        body: format!("Version {} is the latest release.", data::VERSION),
                    };
                }
                Err(e) if self.sh.updates.manual => {
                    self.dialog = Dialog::Message { title: "Couldn't check for updates".into(), body: e };
                }
                _ => {} // quiet for the automatic start-up check
            }
        }
        let installed = self.sh.updates.install.as_ref().and_then(|s| s.lock().ok().and_then(|mut g| g.install.take()));
        if let Some(result) = installed {
            self.sh.updates.install = None;
            match result.and_then(|exe| {
                self.save_all();
                updater::relaunch(&exe)
            }) {
                Ok(()) => self.sh.ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Err(e) => self.dialog = Dialog::UpdateFailed(e),
            }
        }
    }

    fn handle_requests(&mut self) {
        for r in std::mem::take(&mut self.sh.requests) {
            match r {
                Request::Home => self.go_home(),
                Request::ReleaseNotes(v, n) => self.dialog = Dialog::ReleaseNotes(v, n),
                Request::SaveAll => self.save_all(),
                Request::OpenTool(id) => {
                    if let Some(i) = self.tools.iter().position(|t| t.id() == id) {
                        let _ = self.open_tool(i);
                    }
                }
                Request::BuildGameData => self.start_build(None),
                r @ (Request::StartPlan(_) | Request::OpenPlan(_) | Request::PlanWithPi { .. }) => {
                    let from = match self.screen {
                        Screen::Tool(i) => self.tools.get(i).map(|t| t.id()),
                        _ => None,
                    };
                    let target = r.target();
                    if let Some(i) = self.tools.iter().position(|t| Some(t.id()) == target)
                        && self.open_tool(i)
                    {
                        self.tools[i].receive(r, from, &mut self.sh);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------ menus
    fn menu_bar(&mut self, ui: &mut Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if matches!(self.screen, Screen::Tool(_)) {
                    if ui.add(egui::Button::new("Home").shortcut_text("Ctrl+H")).clicked() {
                        self.go_home();
                        ui.close();
                    }
                    ui.separator();
                }
                if ui.button("Download / update game data").clicked() {
                    self.start_build(None);
                }
                if ui.button("Build from a local SDE zip…").clicked()
                    && let Some(p) = rfd::FileDialog::new().add_filter("Zip", &["zip"]).pick_file()
                {
                    self.start_build(Some(p));
                }
                ui.separator();
                if ui.add(egui::Button::new("Preferences…").shortcut_text("Ctrl+,")).clicked() {
                    self.dialog = Dialog::Preferences;
                }
                if ui.button("Open data folder").clicked() {
                    self.sh.open_data_folder();
                }
                ui.separator();
                if ui.button("Quit").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Characters", |ui| self.characters_menu(ui));
            if self.screen == Screen::Hub {
                ui.menu_button("Hub", |ui| hub::menu(ui, &self.sh, &self.tools, &mut self.hub));
            }
            ui.menu_button("Help", |ui| {
                if ui.button("Check for updates…").clicked() {
                    self.sh.updates.hidden = false;
                    if self.sh.updates.avail.is_none() {
                        self.sh.check_for_updates(true);
                    }
                    ui.close();
                }
                if ui.button(format!("What's new in {}", data::VERSION)).clicked() {
                    self.dialog = Dialog::WhatsNew;
                    ui.close();
                }
                if ui.button(format!("About {}", data::APP_NAME)).clicked() {
                    self.dialog = Dialog::About;
                    ui.close();
                }
            });
            // The open tool's own menu comes after the core ones.
            if let Screen::Tool(i) = self.screen {
                ui.separator();
                let name = RichText::new(self.tools[i].name()).color(GOLD_PALE).strong();
                ui.menu_button(name, |ui| self.tools[i].menu(ui, &mut self.sh));
            }
        });
    }

    fn characters_menu(&mut self, ui: &mut Ui) {
        let sh = &mut self.sh;
        if ui.button("Log in with EVE (add character)…").clicked() {
            sh.start_login();
            ui.close();
        }
        let can_sync = !sh.accounts.is_empty() && sh.sync.is_none();
        if ui.add_enabled(can_sync, egui::Button::new("Sync now")).clicked() {
            sh.start_sync(true);
            ui.close();
        }
        if !sh.accounts.is_empty() {
            ui.separator();
        }
        let mut remove = None;
        let mut relogin = false;
        for a in sh.accounts.iter() {
            ui.menu_button(if a.needs_login { format!("{}  (log in again)", a.name) } else { a.name.clone() }, |ui| {
                if a.needs_login && ui.button("Log in again…").clicked() {
                    relogin = true;
                    ui.close();
                }
                if ui.button("Remove this character").clicked() {
                    remove = Some(a.character_id);
                    ui.close();
                }
            });
        }
        if relogin {
            sh.start_login();
        }
        if let Some(id) = remove {
            Arc::make_mut(&mut sh.accounts).retain(|a| a.character_id != id);
            esi::save_accounts(&esi::accounts_path(&sh.dir), &sh.accounts);
            sh.bump();
            sh.sync_status = "Character removed. Sync to update owned blueprints.".into();
        }
    }

    // ------------------------------------------------------------------ dialogs
    fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some(login) = &self.sh.login {
            let url = login.state.lock().map(|g| g.url.clone()).unwrap_or_default();
            let mut cancel = false;
            egui::Modal::new(egui::Id::unique("login")).show(ctx, |ui| {
                ui.set_width(440.0);
                ui.label(RichText::new("Log in with EVE").font(font_bold(17.0)));
                ui.add_space(6.0);
                ui.label(
                    "Your browser should have opened EVE's login page. Pick a character and approve access \
                     to its blueprints, then come back here.",
                );
                ui.label(RichText::new("Tetherworks only reads: blueprints, jobs, skills, implants, colonies, wallet and assets. It never changes anything.").color(MUTED));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    if ui.button("Open the page again").clicked() {
                        esi::open_in_browser(&url);
                    }
                    if ui.button("Copy link").clicked() {
                        ui.ctx().copy_text(url.clone());
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
            if cancel {
                login.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                self.sh.login = None;
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
            return;
        }
        if let Some(p) = &self.build {
            let (msg, done, total) = p.lock().map(|g| (g.message.clone(), g.done, g.total)).unwrap_or_default();
            egui::Modal::new(egui::Id::unique("build")).show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(RichText::new("Updating game data").font(font_bold(16.0)));
                ui.add_space(6.0);
                let (frac, text) = if total > 100 {
                    (done as f32 / total as f32, format!("{msg}  {:.1} / {:.1} MB", done as f64 / 1e6, total as f64 / 1e6))
                } else if total > 0 {
                    (done as f32 / total as f32, msg)
                } else {
                    (0.0, format!("{msg}  {:.1} MB", done as f64 / 1e6))
                };
                ui.label(text);
                ui.add(egui::ProgressBar::new(frac).fill(GOLD).desired_height(8.0));
            });
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        if matches!(self.dialog, Dialog::None) && !self.set_aside.is_empty() {
            let files = std::mem::take(&mut self.set_aside).iter().map(|n| format!("• {n}")).collect::<Vec<_>>().join("\n");
            self.dialog = Dialog::Message {
                title: "Some saved data couldn't be read".into(),
                body: format!(
                    "These files couldn't be read, so Tetherworks started without them. Nothing was deleted: \
                     each was copied in your data folder ({}):\n\n{files}\n\n\
                     If one came from a newer version of Tetherworks, updating will read it again \
                     (rename the copy back to its original name with Tetherworks closed).",
                    self.sh.dir.display()
                ),
            };
        }
        let mut close = false;
        match &self.dialog {
            Dialog::None => {}
            Dialog::FirstRun => {
                let mut action = 0;
                egui::Modal::new(egui::Id::unique("first")).show(ctx, |ui| {
                    ui.set_width(440.0);
                    ui.label(RichText::new("Game data needed").font(font_bold(17.0)));
                    ui.add_space(6.0);
                    ui.label(
                        "Tetherworks needs the list of blueprints from EVE's official Static Data Export.\n\n\
                         Download it now? It's a one-off download of roughly 100 MB; only the blueprint list is kept.",
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(RichText::new("Download").color(GROUND).font(font_bold(13.5))).fill(GOLD)).clicked() {
                            action = 1;
                        }
                        if ui.button("Use a local SDE zip…").clicked() {
                            action = 2;
                        }
                        if ui.button("Later").clicked() {
                            action = 3;
                        }
                    });
                });
                match action {
                    1 => {
                        close = true;
                        self.start_build(None);
                    }
                    2 => {
                        close = true;
                        if let Some(p) = rfd::FileDialog::new().add_filter("Zip", &["zip"]).pick_file() {
                            self.start_build(Some(p));
                        }
                    }
                    3 => close = true,
                    _ => {}
                }
            }
            Dialog::Message { title, body } => {
                let r = egui::Modal::new(egui::Id::unique("msg")).show(ctx, |ui| {
                    ui.set_width(420.0);
                    ui.label(RichText::new(title).font(font_bold(16.0)));
                    ui.add_space(6.0);
                    ui.label(body);
                    ui.add_space(10.0);
                    ui.button("OK").clicked()
                });
                close = r.inner || r.should_close();
            }
            Dialog::ReleaseNotes(version, notes) => {
                let r = egui::Modal::new(egui::Id::unique("notes")).show(ctx, |ui| {
                    ui.set_width(460.0);
                    ui.label(RichText::new(format!("What's new in {version}")).font(font_bold(16.0)));
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| notes_ui(ui, notes));
                    ui.add_space(10.0);
                    ui.button("Close").clicked()
                });
                close = r.inner || r.should_close();
            }
            Dialog::WhatsNew => {
                let releases = changelog::releases();
                let (current, earlier): (Vec<_>, Vec<_>) = releases.into_iter().partition(|r| r.version == data::VERSION);
                let r = egui::Modal::new(egui::Id::unique("whatsnew")).show(ctx, |ui| {
                    ui.set_width(500.0);
                    ui.label(RichText::new(format!("What's new in {}", data::VERSION)).font(font_bold(16.0)));
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                        notes_ui(ui, current.first().map(|r| r.notes.as_str()).unwrap_or_default());
                        if !earlier.is_empty() {
                            ui.add_space(10.0);
                            ui.separator();
                            ui.label(RichText::new("EARLIER VERSIONS").font(font_bold(11.0)).color(MUTED));
                            for rel in &earlier {
                                egui::CollapsingHeader::new(RichText::new(&rel.version).font(font_bold(13.5)))
                                    .id_salt(("whatsnew", &rel.version))
                                    .default_open(false)
                                    .show(ui, |ui| notes_ui(ui, &rel.notes));
                            }
                        }
                    });
                    ui.add_space(10.0);
                    let mut close = false;
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            close = shaped_button(ui, "Close", false, 28.0).clicked();
                        });
                    });
                    close
                });
                close = r.inner || r.should_close();
            }
            Dialog::UpdateFailed(msg) => {
                let msg = msg.clone();
                let mut open_page = false;
                let r = egui::Modal::new(egui::Id::unique("updfail")).show(ctx, |ui| {
                    ui.set_width(440.0);
                    ui.label(RichText::new("Update didn't complete").font(font_bold(16.0)));
                    ui.add_space(6.0);
                    ui.label(msg.as_str());
                    ui.label(RichText::new("Your current version is untouched.").color(MUTED));
                    ui.add_space(10.0);
                    let mut close = false;
                    ui.horizontal(|ui| {
                        open_page = ui.button("Open releases page").clicked();
                        close = ui.button("Close").clicked();
                    });
                    close
                });
                if open_page {
                    esi::open_in_browser(&updater::releases_page());
                }
                close = r.inner || r.should_close();
            }
            Dialog::Preferences => {
                let mut picked = None;
                let mut anim_changed = None;
                let mut hub_lock = self.hub.locked();
                let was_locked = hub_lock;
                let mut hub_reset = false;
                let mut hub_start = self.sh.settings.get::<bool>(HUB_ON_START).unwrap_or(false);
                let start_before = hub_start;
                let mut hub_cols = self.hub.columns();
                let cols_before = hub_cols;
                let cols_shown = self.hub.shown_cols();
                let r = egui::Modal::new(egui::Id::unique("prefs")).show(ctx, |ui| {
                    ui.set_width(560.0);
                    ui.label(RichText::new("Preferences").font(font_bold(18.0)));
                    ui.add_space(10.0);
                    ui.label(RichText::new("APPEARANCE").font(font_bold(11.0)).color(MUTED));
                    ui.label(RichText::new("Card style: the shape of cards, slots, buttons and panels.").color(MUTED));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        for style in CardStyle::ALL {
                            if style_tile(ui, style, card_style() == style).clicked() {
                                picked = Some(style);
                            }
                        }
                    });
                    ui.add_space(12.0);
                    let mut anim = animations();
                    if ui
                        .checkbox(&mut anim, "Animations")
                        .on_hover_text(
                            "Gold sweep and corner motifs on blueprint cards with running jobs, and the sweep \
                             on group cards while one of their blueprints is being ME/TE researched",
                        )
                        .changed()
                    {
                        anim_changed = Some(anim);
                    }
                    ui.add_space(14.0);
                    ui.label(RichText::new("HUB").font(font_bold(11.0)).color(MUTED));
                    ui.checkbox(&mut hub_start, "Always open the hub on start")
                        .on_hover_text("Untick to start where you left off: the tool you used last, or the hub");
                    ui.checkbox(&mut hub_lock, "Lock hub layout")
                        .on_hover_text("Hub tiles, characters and links only click: no dragging, resizing or section editing");
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Columns").color(MUTED));
                        hub::columns_picker(ui, &mut hub_cols, cols_shown);
                    });
                    ui.label(RichText::new(hub::columns_hint(hub_cols)).color(MUTED).font(font(12.0)));
                    ui.add_space(4.0);
                    // reset asks once more before it puts everything back
                    let confirm = egui::Id::unique("hub_reset_confirm");
                    let asking = ui.ctx().data(|d| d.get_temp::<bool>(confirm)).unwrap_or(false);
                    ui.horizontal(|ui| {
                        if !asking {
                            if shaped_button(ui, "Reset hub layout", false, 28.0)
                                .on_hover_text("Put every tile, character and link back where they start, hidden ones too, in Tools, EVE Characters and Links")
                                .clicked()
                            {
                                ui.ctx().data_mut(|d| d.insert_temp(confirm, true));
                            }
                        } else {
                            ui.label(RichText::new("Put everything back in Tools, EVE Characters and Links?").color(MUTED).font(font(12.0)));
                            if shaped_button(ui, "Reset", true, 28.0).clicked() {
                                hub_reset = true;
                                ui.ctx().data_mut(|d| d.remove::<bool>(confirm));
                            }
                            if shaped_button(ui, "Cancel", false, 28.0).clicked() {
                                ui.ctx().data_mut(|d| d.remove::<bool>(confirm));
                            }
                        }
                    });
                    ui.add_space(12.0);
                    let mut close = false;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Saved automatically.").color(MUTED).font(font(12.0)));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            close = shaped_button(ui, "Close", false, 28.0).clicked();
                        });
                    });
                    close
                });
                if let Some(style) = picked {
                    set_card_style(ctx, style);
                }
                if let Some(on) = anim_changed {
                    set_animations(on);
                }
                if picked.is_some() || anim_changed.is_some() {
                    self.store_own_settings();
                    self.sh.settings.save();
                }
                if hub_start != start_before {
                    self.sh.settings.set(HUB_ON_START, hub_start);
                    self.sh.settings.save();
                }
                if hub_lock != was_locked {
                    self.hub.set_locked(&mut self.sh, hub_lock);
                }
                if hub_cols != cols_before {
                    self.hub.set_columns(&mut self.sh, hub_cols);
                }
                if hub_reset {
                    self.hub.reset_layout(&mut self.sh);
                }
                close = r.inner || r.should_close();
            }
            Dialog::About => {
                let mut open_folder = false;
                let r = egui::Modal::new(egui::Id::unique("about")).show(ctx, |ui| {
                    ui.set_width(450.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(data::APP_NAME).font(font_bold(18.0)));
                        ui.label(RichText::new(format!("v{}", data::VERSION)).font(font_bold(14.0)).color(GOLD));
                    });
                    ui.label(RichText::new(data::APP_TAGLINE).color(GOLD));
                    ui.label(RichText::new("by Unanimus").color(MUTED));
                    ui.add_space(8.0);
                    ui.label("Industry and blueprint tools for EVE Online.");
                    ui.add_space(6.0);
                    ui.label(RichText::new(format!("Data folder: {}", self.sh.dir.display())).color(MUTED).font(font(11.5)));
                    ui.label(
                        RichText::new("Game data and images © CCP hf. UI font: Inter (SIL Open Font License).")
                            .color(MUTED)
                            .font(font(11.5)),
                    );
                    ui.add_space(6.0);
                    ui.label(hub::donate_text(ui.available_width()));
                    ui.add_space(10.0);
                    let mut close = false;
                    ui.horizontal(|ui| {
                        if ui.button("Open data folder").clicked() {
                            open_folder = true;
                        }
                        close = ui.button("Close").clicked();
                    });
                    close
                });
                if open_folder {
                    self.sh.open_data_folder();
                }
                close = r.inner || r.should_close();
            }
        }
        if close {
            self.dialog = Dialog::None;
        }
    }

    fn test_hook(&mut self, ctx: &egui::Context) {
        let Some(t) = &mut self.test else { return };
        t.frame += 1;
        if t.frame == 1 && std::env::var_os("BPO_TEST_LOGIN").is_some() {
            self.sh.start_login();
        }
        let Some(t) = &mut self.test else { return };
        if t.frame == 8 {
            let out = t.out.clone();
            let done = t.done.clone();
            let ctx2 = ctx.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                let [w, h] = img.size;
                let bytes: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
                    let _ = buf.save(&out);
                }
                done.store(true, std::sync::atomic::Ordering::SeqCst);
                ctx2.request_repaint();
            })));
        }
        if t.done.load(std::sync::atomic::Ordering::SeqCst) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint();
    }
}

impl eframe::App for TetherworksApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        for t in &mut self.tools {
            t.tick(&mut self.sh);
        }
        if !self.started_sync && self.test.is_none() && !self.sh.accounts.is_empty() && !self.sh.entries.is_empty() {
            self.started_sync = true;
            self.sh.start_sync(false); // pick up changes since last time
        }
        if !self.checked_updates && self.test.is_none() {
            self.checked_updates = true;
            self.sh.check_for_updates(false);
        }
        self.poll_build();
        self.poll_esi();
        self.poll_updates();
        if !self.modal_open() {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Comma)) {
                self.dialog = Dialog::Preferences;
            }
            if matches!(self.screen, Screen::Tool(_)) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::H)) {
                self.go_home();
            }
        }

        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        match self.screen {
            Screen::Hub => {
                if let Some(i) = hub::show(ui, &mut self.sh, &self.tools, &mut self.hub) {
                    let _ = self.open_tool(i);
                }
            }
            Screen::Tool(i) => self.tools[i].ui(ui, &mut self.sh),
        }
        self.dialogs(&ctx);
        if let Screen::Tool(i) = self.screen {
            self.tools[i].dialogs(&ctx, &mut self.sh);
        }
        self.handle_requests();

        let mut changed = false;
        for t in &mut self.tools {
            if t.settings_changed() {
                t.store_settings(&mut self.sh.settings);
                changed = true;
            }
        }
        if changed {
            self.sh.settings.save();
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            for t in &mut self.tools {
                t.save();
            }
        }
        self.test_hook(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        for t in &mut self.tools {
            t.save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_on_the_hub_or_the_last_tool() {
        let dir = std::env::temp_dir().join(format!("tetherworks-start-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = Settings::load(&dir);
        let find = |id: &str| (id == "industry").then_some(1);
        assert_eq!(start_screen(&s, find), Screen::Hub, "first run");
        s.set("last_tool", "industry");
        assert_eq!(start_screen(&s, find), Screen::Tool(1));
        s.set(HUB_ON_START, true);
        assert_eq!(start_screen(&s, find), Screen::Hub);
        assert_eq!(s.get::<String>("last_tool").as_deref(), Some("industry"), "still remembered");
        s.set(HUB_ON_START, false);
        assert_eq!(start_screen(&s, find), Screen::Tool(1));
        s.set("last_tool", "gone");
        assert_eq!(start_screen(&s, find), Screen::Hub);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
