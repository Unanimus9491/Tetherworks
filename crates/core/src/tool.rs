//! The interface every Tetherworks tool implements, so the shell can host it. Tools depend only on
//! this crate, never on each other or on the app; they ask the shell for things through
//! [`crate::shared::Request`].

use crate::esi::SyncResult;
use crate::settings::Settings;
use crate::shared::{Request, Shared};
use eframe::egui::{self, Ui};

/// What a tool's hub tile shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    /// Progress dial: (outer ring, inner ring), each 0..=1. The centre shows the outer ring as a %.
    pub dial: Option<(f32, f32)>,
    /// Stat lines beside the dial, each made of styled pieces.
    pub lines: Vec<Vec<(String, Tone)>>,
    /// The one thing a narrow (one-cell-wide, two-tall) hub tile shows under its name.
    pub feature: Option<Feature>,
}

/// A narrow hub tile's picture.
#[derive(Clone, Debug, PartialEq)]
pub enum Feature {
    /// A ring filled to `frac` (0..=1) with `centre` in it (e.g. time left) and `label` under it.
    Progress { frac: f32, centre: String, label: String },
    /// A big `value`, its `unit` under it, then `label`.
    Figure { value: String, unit: String, label: String },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tone {
    Muted,
    Bold,
    Gold,
    Pale,
}

pub trait Tool {
    /// Stable ID, saved as `last_tool` in settings.json.
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    /// One line for the hub tile.
    fn tagline(&self) -> &'static str;
    /// The hub tile's icon.
    fn icon(&self) -> Icon;
    /// Runs every frame, whether or not the tool is showing: pick up shared changes, autosave.
    fn tick(&mut self, sh: &mut Shared);
    /// Draws the tool: its side panels and central panel.
    fn ui(&mut self, ui: &mut Ui, sh: &mut Shared);
    /// The tool's own menu, shown after File, Characters and Help while it's open.
    fn menu(&mut self, ui: &mut Ui, sh: &mut Shared);
    /// Stats for the hub tile.
    fn summary(&self, sh: &Shared) -> Summary;
    /// Apply a finished EVE sync. Returns a short description of what changed, for the status line.
    fn apply_sync(&mut self, _r: &SyncResult) -> Option<String> {
        None
    }
    /// One of the tool's own dialogs is open (so the shell holds back its shortcuts).
    fn modal_open(&self) -> bool {
        false
    }
    /// Write the tool's keys into settings. Called when [`Tool::settings_changed`] says so.
    fn store_settings(&self, _s: &mut Settings) {}
    /// True once after the tool changed something it keeps in settings.json.
    fn settings_changed(&mut self) -> bool {
        false
    }
    /// Save the tool's data now (closing, or about to update).
    fn save(&mut self) {}
    /// Where the tool is in its life (see [`Stage`]). New tools start In development.
    fn stage(&self) -> Stage {
        Stage::Released
    }
    /// A request handed over by another tool (see [`Request::target`]). The shell has already
    /// switched to this tool; `from` is the ID of the tool that sent it.
    fn receive(&mut self, _r: Request, _from: Option<&'static str>, _sh: &mut Shared) {}
    /// Something to draw over everything (the tool's dialogs). Only called while it's showing.
    fn dialogs(&mut self, _ctx: &egui::Context, _sh: &mut Shared) {}
}

/// How far along a tool is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    /// Being built: only the developer can open it (its hub tile says DEV); everyone else sees "Coming soon".
    InDevelopment,
    /// Works and is open to everyone, with a BETA chip on its tile and a Beta pill by its title while
    /// it's smoothed out.
    Beta,
    Released,
}

impl Stage {
    fn from_key(s: &str) -> Option<Stage> {
        match s {
            "dev" => Some(Stage::InDevelopment),
            "beta" => Some(Stage::Beta),
            "released" => Some(Stage::Released),
            _ => None,
        }
    }
}

/// The EVE character whose login unlocks tools that aren't ready yet.
pub const DEVELOPER: &str = "Unanimus";

/// The developer's character is logged in to Tetherworks. A quiet check on the saved character list:
/// no network, no message either way.
pub fn is_developer(sh: &Shared) -> bool {
    sh.accounts.iter().any(|a| a.name.eq_ignore_ascii_case(DEVELOPER))
}

/// The tool's stage. (Screenshot runs can force one with BPO_TEST_STAGE=<tool id>:<dev|beta|released>.)
pub fn stage(tool: &dyn Tool, sh: &Shared) -> Stage {
    if sh.test
        && let Ok(v) = std::env::var("BPO_TEST_STAGE")
        && let Some((id, s)) = v.split_once(':')
        && id == tool.id()
        && let Some(s) = Stage::from_key(s)
    {
        return s;
    }
    tool.stage()
}

/// Whether `tool` can be opened: it's out (Beta or Released), or the developer is logged in.
pub fn usable(tool: &dyn Tool, sh: &Shared) -> bool {
    stage(tool, sh) != Stage::InDevelopment || is_developer(sh)
}

/// The tool is in development and only open because the developer is logged in (its hub tile says DEV).
pub fn dev_only(tool: &dyn Tool, sh: &Shared) -> bool {
    stage(tool, sh) == Stage::InDevelopment && is_developer(sh)
}

/// Line-art icons the hub draws for tool tiles.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Icon {
    Blueprint,
    Industry,
    Planet,
    Mining,
    /// A market stall with a price tag (NPC Market).
    Market,
    /// A vault door with a wheel handle (Hoarder's Vault).
    Vault,
}
