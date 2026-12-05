//! Game data shared by every tool: the blueprint list (built from EVE's Static Data Export),
//! app constants and the data folder. File formats match the earlier Python version, so
//! existing `bpos.json` and the icon cache carry straight over.

use crate::recipes::{Activity as RecipeActivity, Item, Recipe, Recipes};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const APP_NAME: &str = "Tetherworks";
pub const APP_TAGLINE: &str = "Industry & Blueprint Suite";
/// Data folder names used before the renames (newest first). The first one found is moved to the
/// new name on first run.
const LEGACY_DIR_NAMES: &[&str] = &["Slipway", "EVE BPO Tracker"];
/// From Cargo.toml at build time.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const SDE_URL: &str =
    "https://developers.eveonline.com/static-data/eve-online-static-data-latest-jsonl.zip";
pub const USER_AGENT: &str = concat!("Tetherworks/", env!("CARGO_PKG_VERSION"), " (github.com/Unanimus9491/Tetherworks)");
pub const ME_MAX: u8 = 10;
pub const TE_MAX: u8 = 20;

pub const TABS: [&str; 9] = [
    "All", "Ships", "Modules", "Charges", "Drones", "Structures", "Components", "Reactions", "Other",
];

/// Product category (from the SDE) -> tab in the blueprint collection.
pub fn tab_for(kind: &str, category: &str) -> &'static str {
    if kind == "reaction" {
        return "Reactions";
    }
    match category {
        "Ship" => "Ships",
        "Module" | "Subsystem" => "Modules", // T3 subsystems fit like modules
        "Charge" => "Charges",
        "Drone" | "Fighter" => "Drones",
        "Structure" | "Structure Module" | "Starbase" | "Deployable" | "Orbitals"
        | "Sovereignty Structures" | "Infrastructure Upgrades" => "Structures",
        "Commodity" | "Material" => "Components",
        _ => "Other",
    }
}

/// Ship groups in in-game ship tree order, read along each line of the tree:
/// the Tech I hull first (Navy hulls share its group), then its branches, nearest first.
/// Empire lines come first, then capitals, haulers and the ORE (mining) tree.
/// The SDE has no layout for the ship tree, so this list is maintained by hand.
/// Groups not listed here go after these, alphabetically.
pub const SHIP_TREE_ORDER: &[&str] = &[
    // starter hulls
    "Corvette", "Shuttle",
    // frigate line
    "Frigate", "Interceptor", "Assault Frigate", "Covert Ops", "Stealth Bomber",
    "Electronic Attack Ship", "Logistics Frigate", "Prototype Exploration Ship",
    // destroyer line
    "Destroyer", "Interdictor", "Command Destroyer", "Tactical Destroyer",
    // cruiser line
    "Cruiser", "Combat Recon Ship", "Force Recon Ship", "Heavy Assault Cruiser",
    "Heavy Interdiction Cruiser", "Logistics", "Strategic Cruiser", "Flag Cruiser",
    // battlecruiser line
    "Combat Battlecruiser", "Attack Battlecruiser", "Command Ship",
    // battleship line
    "Battleship", "Black Ops", "Marauder",
    // capitals
    // (command carriers share the Carrier group)
    "Dreadnought", "Lancer Dreadnought", "Carrier", "Supercarrier", "Force Auxiliary", "Titan",
    // empire haulers
    "Hauler", "Industrial", "Deep Space Transport", "Blockade Runner", "Freighter", "Jump Freighter",
    // ORE (mining) tree; mining destroyers share the Destroyer group, the ORE hauler shares Hauler
    "Mining Frigate", "Expedition Frigate", "Mining Barge", "Exhumer",
    "Industrial Command Ship", "Capital Industrial Ship",
];

/// Market groups that are too broad to be a section on their own, so they're split one
/// level deeper (e.g. Turrets & Launchers -> Missile Launchers, Hybrid Turrets, …;
/// Components -> Advanced Components, Capital Components, R.A.M., …).
pub const SPLIT_SECTIONS: &[&str] = &["Turrets & Launchers", "Rigs", "Components"];

/// The header a blueprint is listed under in group view. Ships keep their hull group
/// (they follow the ship tree) and reactions keep theirs; everything else uses the
/// in-game market tree, so e.g. light, heavy, auto-targeting and assault missiles all
/// sit under one "Missiles" section rather than a section each.
/// Falls back to the item group when there's no market path (unlisted items, older data).
pub fn section_for(e: &Entry) -> String {
    if e.category == "Ship" || e.kind == "reaction" {
        return e.group.clone();
    }
    // market_path[0] is the top level (e.g. "Ammunition & Charges"), [1] the section.
    match e.market_path.get(1) {
        Some(s) if SPLIT_SECTIONS.contains(&s.as_str()) => e.market_path.get(2).unwrap_or(s).clone(),
        Some(s) => s.clone(),
        None => e.group.clone(),
    }
}

/// Sort position of a group: ship groups follow the ship tree, everything else is alphabetical.
pub fn group_rank(category: &str, group: &str) -> usize {
    if category == "Ship" {
        SHIP_TREE_ORDER.iter().position(|g| *g == group).unwrap_or(SHIP_TREE_ORDER.len())
    } else {
        0
    }
}

fn meta_group_name(id: u32) -> Option<&'static str> {
    Some(match id {
        1 => "Tech I",
        2 => "Tech II",
        3 => "Storyline",
        4 => "Faction",
        5 => "Officer",
        6 => "Deadspace",
        14 => "Tech III",
        _ => return None,
    })
}

// ----------------------------------------------------------------------------- paths
pub fn data_dir() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    }
    .unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join(APP_NAME);
    let legacy = LEGACY_DIR_NAMES.iter().map(|n| base.join(n)).find(|p| p.is_dir());
    if let Some(legacy) = legacy.filter(|_| !dir.exists()) {
        // Carry existing progress over from the pre-rename folder. If the move fails
        // (e.g. the folder is open elsewhere), keep using the old one so nothing is lost.
        if fs::rename(&legacy, &dir).is_err() {
            let _ = fs::create_dir_all(legacy.join("icons"));
            return legacy;
        }
    }
    let _ = fs::create_dir_all(dir.join("icons"));
    dir
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(tmp, path)
}

// ----------------------------------------------------------------------------- reading data files safely
/// Files set aside this session because they couldn't be read: "plans.json → plans.corrupt-….json".
/// The shell shows them once at start-up (`take_set_aside`).
static SET_ASIDE: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Reads a JSON data file the user would lose work in (plans, settings, logins, collection).
/// Missing file → `None` (a normal fresh start). A file that exists but can't be read or parsed
/// (damaged, or written by a newer version) is first copied aside as
/// `<name>.corrupt-<YYYYMMDD-HHMMSS>.json`, never over an earlier copy, and noted for the start-up
/// message; then `None`, so the app starts empty instead of failing. The original stays recoverable.
pub fn load_or_set_aside<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => String::new(), // unreadable (e.g. not UTF-8): set it aside like a parse failure
    };
    if !text.is_empty()
        && let Ok(v) = serde_json::from_str(&text)
    {
        return Some(v);
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let note = match set_aside_path(path).and_then(|to| fs::copy(path, &to).ok().map(|_| to)) {
        Some(to) => format!("{name} → {}", to.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()),
        None => format!("{name} (couldn't make a copy)"),
    };
    if let Ok(mut g) = SET_ASIDE.lock() {
        g.push(note);
    }
    None
}

/// The files set aside so far, emptying the list.
pub fn take_set_aside() -> Vec<String> {
    SET_ASIDE.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default()
}

/// `plans.json` → `plans.corrupt-20261201-093000.json` (then `-2`, `-3`… if that exists).
fn set_aside_path(path: &Path) -> Option<PathBuf> {
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let base = format!("{stem}.corrupt-{}", stamp(secs));
    (1..1000).map(|i| if i == 1 { format!("{base}.json") } else { format!("{base}-{i}.json") }).map(|n| path.with_file_name(n)).find(|p| !p.exists())
}

/// UTC "YYYYMMDD-HHMMSS" from Unix seconds (no date crate needed).
fn stamp(secs: u64) -> String {
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    // days since 1970-01-01 → civil date (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Fewest blueprints a real game data build can have (EVE has thousands).
pub const MIN_BLUEPRINTS: usize = 1000;

/// Checks a fresh game data build before it replaces the current one. A real patch never removes
/// a fifth of all blueprints or recipes, so a big drop means CCP changed the data format and rows
/// were skipped: keep the old data instead (resilience rule: never replace good data with a partial build).
pub fn check_new_data(new_blueprints: usize, new_recipes: usize, cur_blueprints: usize, cur_recipes: usize) -> Result<(), String> {
    let short = |new: usize, cur: usize| new * 5 < cur * 4; // under 80%
    if new_blueprints < MIN_BLUEPRINTS || short(new_blueprints, cur_blueprints) || short(new_recipes, cur_recipes) {
        let had = if cur_blueprints > 0 {
            format!(", you have {cur_blueprints} ({cur_recipes} recipes)")
        } else {
            String::new()
        };
        return Err(format!(
            "The new game data looks incomplete: {new_blueprints} blueprints ({new_recipes} recipes){had}.\n\n\
             Your existing data was kept. CCP may have changed the data format, so Tetherworks may need an update."
        ));
    }
    Ok(())
}

// ----------------------------------------------------------------------------- blueprint entries
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub id: u32,
    pub name: String,
    pub product_id: u32,
    #[serde(default)]
    pub product_name: String,
    #[serde(default)]
    pub tab: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub tech: String,
    #[serde(default)]
    pub market: bool,
    #[serde(default)]
    pub kind: String,
    #[serde(default = "yes")]
    pub researchable: bool,
    /// The product's place in the in-game market tree, top level first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub market_path: Vec<String>,
    /// Header in group view; worked out on load (see `section_for`), not saved.
    #[serde(skip)]
    pub section: String,
}
fn yes() -> bool {
    true
}

impl Entry {
    /// Card title: drop the " Blueprint" / " Reaction Formula" suffix.
    pub fn short_name(&self) -> &str {
        self.name
            .strip_suffix(" Blueprint")
            .or_else(|| self.name.strip_suffix(" Reaction Formula"))
            .unwrap_or(&self.name)
    }
}

pub fn load_entries(path: &Path) -> Option<Vec<Entry>> {
    let text = fs::read_to_string(path).ok()?;
    let mut entries: Vec<Entry> = serde_json::from_str(&text).ok()?;
    for e in &mut entries {
        // Apply current tab rules, so changes don't need a data rebuild.
        e.tab = tab_for(&e.kind, &e.category).to_string();
        e.section = section_for(e);
    }
    Some(entries)
}

// ----------------------------------------------------------------------------- SDE builder
#[derive(Default)]
pub struct BuildProgress {
    pub message: String,
    pub done: u64,
    pub total: u64,
    pub result: Option<Result<Dataset, String>>,
}
pub type Progress = Arc<Mutex<BuildProgress>>;

fn report(p: &Progress, msg: &str, done: u64, total: u64) {
    if let Ok(mut g) = p.lock() {
        g.message = msg.to_string();
        g.done = done;
        g.total = total;
    }
}

/// A name in the SDE: one string, or one per language.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum Name {
    Langs(HashMap<String, String>),
    Plain(String),
}
impl Name {
    /// The English name (or any, if there's no English).
    pub fn en(self) -> String {
        match self {
            Name::Plain(s) => s,
            Name::Langs(mut m) => m
                .remove("en")
                .or_else(|| m.into_values().next())
                .unwrap_or_default(),
        }
    }
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct NamedRow {
    _key: u32,
    name: Option<Name>,
    categoryID: Option<u32>,
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct TypeRow {
    _key: u32,
    name: Option<Name>,
    groupID: Option<u32>,
    #[serde(default)]
    published: bool,
    marketGroupID: Option<u32>,
    metaGroupID: Option<u32>,
    techLevel: Option<u32>,
    #[serde(default)]
    volume: Option<f64>,
    #[serde(default)]
    capacity: Option<f64>,
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct MarketGroupRow {
    _key: u32,
    name: Option<Name>,
    parentGroupID: Option<u32>,
}

/// Market group names from the top level down to `id`.
fn market_path(id: Option<u32>, groups: &HashMap<u32, (String, Option<u32>)>) -> Vec<String> {
    let mut path = Vec::new();
    let mut cur = id;
    while let Some((name, parent)) = cur.and_then(|g| groups.get(&g)) {
        path.push(name.clone());
        cur = *parent;
        if path.len() > 16 {
            break; // guard against a loop in bad data
        }
    }
    path.reverse();
    path
}

struct TypeInfo {
    name: String,
    group_id: Option<u32>,
    published: bool,
    market: bool,
    market_group: Option<u32>,
    meta_group: Option<u32>,
    tech_level: Option<u32>,
    volume: f64,
    capacity: f64,
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct BlueprintRow {
    _key: u32,
    #[serde(default)]
    activities: HashMap<String, Activity>,
}
#[derive(Deserialize, Default)]
struct Activity {
    #[serde(default)]
    products: Vec<Product>,
    #[serde(default)]
    materials: Vec<Product>,
    #[serde(default)]
    time: u32,
}
#[derive(Deserialize)]
#[allow(non_snake_case)]
struct Product {
    typeID: u32,
    #[serde(default = "one")]
    quantity: u32,
}
fn one() -> u32 {
    1
}

/// What a game data build produces: the blueprint list (`bpos.json`), recipes (`recipes.json`)
/// and every skill's name and ID (`skill_types.json`).
pub struct Dataset {
    pub entries: Vec<Entry>,
    pub recipes: Recipes,
    pub skills: Vec<SkillType>,
    /// Planetary Interaction data (`pi.json`); empty if the SDE has no PI files.
    pub pi: crate::pi::PiData,
    /// K-space systems and their planets (`map.json`, PI Locations); empty if the SDE has no map files.
    pub map: crate::map::Map,
    /// Mining dogma for the Fleet Planner (`dogma.json`); empty if the SDE has no dogma files.
    pub dogma: crate::dogma::DogmaData,
}

/// A skill from the game data, so tools look skills up by name instead of hard-coding IDs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SkillType {
    pub id: u32,
    pub name: String,
}

pub const SKILL_TYPES_FILE: &str = "skill_types.json";

/// Skill names and IDs from the last game data build (empty until game data is updated by a
/// version that saves them).
pub fn load_skill_types(dir: &Path) -> Vec<SkillType> {
    fs::read_to_string(dir.join(SKILL_TYPES_FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn for_each_line<R: Read>(reader: R, mut f: impl FnMut(&str)) -> std::io::Result<()> {
    for line in BufReader::new(reader).lines() {
        let line = line?;
        let line = line.trim();
        if !line.is_empty() {
            f(line);
        }
    }
    Ok(())
}

fn open_jsonl<'a, R: Read + std::io::Seek>(
    zip: &'a mut zip::ZipArchive<R>,
    basename: &str,
) -> Result<zip::read::ZipFile<'a, R>, String> {
    let name = zip
        .file_names()
        .filter_map(|n| n.ok().map(|n| n.to_string()))
        .find(|n| n.rsplit('/').next() == Some(basename))
        .ok_or_else(|| format!("{basename} not found in the SDE archive"))?;
    zip.by_name(&name).map_err(|e| e.to_string())
}

pub fn build_dataset(zip_path: &Path, p: &Progress) -> Result<Dataset, String> {
    let file = fs::File::open(zip_path).map_err(|e| format!("Couldn't open {}: {e}", zip_path.display()))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("Not a valid zip: {e}"))?;
    let io = |e: std::io::Error| e.to_string();

    report(p, "Reading categories…", 0, 5);
    let mut categories: HashMap<u32, String> = HashMap::new();
    for_each_line(open_jsonl(&mut zip, "categories.jsonl")?, |l| {
        if let Ok(r) = serde_json::from_str::<NamedRow>(l) {
            categories.insert(r._key, r.name.map(Name::en).unwrap_or_default());
        }
    })
    .map_err(io)?;

    report(p, "Reading groups…", 1, 5);
    let mut groups: HashMap<u32, (String, Option<u32>)> = HashMap::new();
    for_each_line(open_jsonl(&mut zip, "groups.jsonl")?, |l| {
        if let Ok(r) = serde_json::from_str::<NamedRow>(l) {
            groups.insert(r._key, (r.name.map(Name::en).unwrap_or_default(), r.categoryID));
        }
    })
    .map_err(io)?;

    // Optional: without it, sections fall back to item groups.
    let mut market_groups: HashMap<u32, (String, Option<u32>)> = HashMap::new();
    if let Ok(f) = open_jsonl(&mut zip, "marketGroups.jsonl") {
        for_each_line(f, |l| {
            if let Ok(r) = serde_json::from_str::<MarketGroupRow>(l) {
                market_groups.insert(r._key, (r.name.map(Name::en).unwrap_or_default(), r.parentGroupID));
            }
        })
        .map_err(io)?;
    }

    report(p, "Reading item types…", 2, 5);
    let mut types: HashMap<u32, TypeInfo> = HashMap::new();
    for_each_line(open_jsonl(&mut zip, "types.jsonl")?, |l| {
        if let Ok(r) = serde_json::from_str::<TypeRow>(l) {
            types.insert(
                r._key,
                TypeInfo {
                    name: r.name.map(Name::en).unwrap_or_default(),
                    group_id: r.groupID,
                    published: r.published,
                    market: r.marketGroupID.is_some(),
                    market_group: r.marketGroupID,
                    meta_group: r.metaGroupID,
                    tech_level: r.techLevel,
                    volume: r.volume.unwrap_or(0.0),
                    capacity: r.capacity.unwrap_or(0.0),
                },
            );
        }
    })
    .map_err(io)?;

    // every published skill (category "Skill"), for character skill lookups by name
    let mut skills: Vec<SkillType> = types
        .iter()
        .filter(|(_, t)| t.published)
        .filter(|(_, t)| {
            let cat = t.group_id.and_then(|g| groups.get(&g)).and_then(|(_, c)| *c).and_then(|c| categories.get(&c));
            cat.is_some_and(|c| c == "Skill")
        })
        .map(|(&id, t)| SkillType { id, name: t.name.clone() })
        .collect();
    skills.sort_by(|a, b| a.name.cmp(&b.name));

    // Planetary Interaction: schematics, plus the dogma (by attribute name) of PI buildings only
    let pi = {
        let sde_types: HashMap<u32, crate::pi::SdeType> = types
            .iter()
            .map(|(&id, t)| {
                let (group, cat) = t.group_id.and_then(|g| groups.get(&g)).cloned().unwrap_or_default();
                let category = cat.and_then(|c| categories.get(&c).cloned()).unwrap_or_default();
                (id, crate::pi::SdeType { name: t.name.clone(), group, category, published: t.published, volume: t.volume, capacity: t.capacity })
            })
            .collect();
        let mut rows: Vec<crate::pi::SchematicRow> = Vec::new();
        if let Ok(f) = open_jsonl(&mut zip, "planetSchematics.jsonl") {
            for_each_line(f, |l| {
                if let Ok(r) = serde_json::from_str::<crate::pi::SchematicRow>(l) {
                    rows.push(r);
                }
            })
            .map_err(io)?;
        }
        let mut attr_names: HashMap<u32, String> = HashMap::new();
        if !rows.is_empty()
            && let Ok(f) = open_jsonl(&mut zip, "dogmaAttributes.jsonl")
        {
            #[derive(Deserialize)]
            struct AttrRow {
                _key: u32,
                name: String,
            }
            for_each_line(f, |l| {
                if let Ok(r) = serde_json::from_str::<AttrRow>(l) {
                    attr_names.insert(r._key, r.name);
                }
            })
            .map_err(io)?;
        }
        let pi_category = crate::pi::pi_category(&sde_types, &rows);
        let mut dogma: HashMap<u32, HashMap<String, f64>> = HashMap::new();
        if !attr_names.is_empty()
            && let Ok(f) = open_jsonl(&mut zip, "typeDogma.jsonl")
        {
            #[derive(Deserialize)]
            #[allow(non_snake_case)]
            struct DogmaRow {
                _key: u32,
                #[serde(default)]
                dogmaAttributes: Vec<DogmaValue>,
            }
            #[derive(Deserialize)]
            #[allow(non_snake_case)]
            struct DogmaValue {
                attributeID: u32,
                value: f64,
            }
            for_each_line(f, |l| {
                if let Ok(r) = serde_json::from_str::<DogmaRow>(l)
                    && sde_types.get(&r._key).is_some_and(|t| t.category == pi_category)
                {
                    let m = r.dogmaAttributes.iter().filter_map(|a| Some((attr_names.get(&a.attributeID)?.clone(), a.value))).collect();
                    dogma.insert(r._key, m);
                }
            })
            .map_err(io)?;
        }
        if rows.is_empty() { crate::pi::PiData::default() } else { crate::pi::build(&sde_types, &dogma, rows) }
    };

    // The map (PI Locations): k-space systems and their planets. Optional: without it, Locations stays empty.
    let map = {
        // regions and constellations: names, and wormhole classes for systems that don't carry their own
        #[derive(Deserialize)]
        #[allow(non_snake_case)]
        struct AreaRow {
            _key: u32,
            name: Option<Name>,
            #[serde(default)]
            wormholeClassID: Option<u8>,
        }
        let mut read_areas = |file: &str| -> Result<HashMap<u32, crate::map::Area>, String> {
            let mut out = HashMap::new();
            if let Ok(f) = open_jsonl(&mut zip, file) {
                for_each_line(f, |l| {
                    if let Ok(r) = serde_json::from_str::<AreaRow>(l) {
                        out.insert(r._key, crate::map::Area { name: r.name.map(Name::en).unwrap_or_default(), class: r.wormholeClassID });
                    }
                })
                .map_err(io)?;
            }
            Ok(out)
        };
        let regions = read_areas("mapRegions.jsonl")?;
        let constellations = read_areas("mapConstellations.jsonl")?;
        let mut systems: Vec<crate::map::SystemRow> = Vec::new();
        if let Ok(f) = open_jsonl(&mut zip, "mapSolarSystems.jsonl") {
            for_each_line(f, |l| {
                if let Ok(r) = serde_json::from_str::<crate::map::SystemRow>(l) {
                    systems.push(r);
                }
            })
            .map_err(io)?;
        }
        let mut planets: Vec<crate::map::PlanetRow> = Vec::new();
        if !systems.is_empty()
            && let Ok(f) = open_jsonl(&mut zip, "mapPlanets.jsonl")
        {
            for_each_line(f, |l| {
                if let Ok(r) = serde_json::from_str::<crate::map::PlanetRow>(l) {
                    planets.push(r);
                }
            })
            .map_err(io)?;
        }
        crate::map::build(systems, planets, &regions, &constellations, |id| types.get(&id).map(|t| t.name.clone()))
    };

    // Mining dogma (Fleet Planner): attributes, effects, burst effects, type lists and compression,
    // trimmed to what can change a mining number. Optional: without the files it stays empty.
    let dogma = {
        let mut b = crate::dogma::Builder::default();
        for (&id, t) in &types {
            let cat = t.group_id.and_then(|g| groups.get(&g)).and_then(|(_, c)| *c).unwrap_or(0);
            b.types.insert(id, (t.name.clone(), t.group_id.unwrap_or(0), cat, t.published, t.volume, t.capacity));
        }
        b.categories = categories.clone();
        b.groups = groups.iter().map(|(&g, (n, _))| (g, n.clone())).collect();
        let mut any = false;
        for (file, read) in [
            ("dogmaAttributes.jsonl", crate::dogma::Builder::attr_line as fn(&mut crate::dogma::Builder, &str)),
            ("dogmaEffects.jsonl", crate::dogma::Builder::effect_line),
            ("typeDogma.jsonl", crate::dogma::Builder::type_dogma_line),
            ("dbuffCollections.jsonl", crate::dogma::Builder::buff_line),
            ("typeLists.jsonl", crate::dogma::Builder::type_list_line),
            ("compressibleTypes.jsonl", crate::dogma::Builder::compressible_line),
        ] {
            if let Ok(f) = open_jsonl(&mut zip, file) {
                any = true;
                for_each_line(f, |l| read(&mut b, l)).map_err(io)?;
            }
        }
        if any { b.finish() } else { crate::dogma::DogmaData::default() }
    };

    report(p, "Reading blueprints…", 3, 5);
    let mut out = Vec::new();
    let mut recipes: Vec<Recipe> = Vec::new();
    for_each_line(open_jsonl(&mut zip, "blueprints.jsonl")?, |l| {
        let Ok(bp) = serde_json::from_str::<BlueprintRow>(l) else { return };
        let Some(bpt) = types.get(&bp._key).filter(|t| t.published) else { return };
        let (kind, act) = if let Some(a) = bp.activities.get("manufacturing").filter(|a| !a.products.is_empty()) {
            ("manufacturing", a)
        } else if let Some(a) = bp.activities.get("reaction").filter(|a| !a.products.is_empty()) {
            ("reaction", a)
        } else {
            return;
        };
        let prod_id = act.products[0].typeID;
        let prod = types.get(&prod_id);
        recipes.push(Recipe {
            blueprint_id: bp._key,
            activity: if kind == "reaction" { RecipeActivity::Reaction } else { RecipeActivity::Manufacturing },
            product_id: prod_id,
            product_qty: act.products[0].quantity.max(1),
            time: act.time,
            materials: act.materials.iter().map(|m| (m.typeID, m.quantity)).collect(),
        });
        let (group, cat_id) = prod
            .and_then(|t| t.group_id)
            .and_then(|g| groups.get(&g).cloned())
            .unwrap_or_else(|| ("Unknown".into(), None));
        let category = cat_id.and_then(|c| categories.get(&c).cloned()).unwrap_or_else(|| "Unknown".into());
        let tech = prod
            .and_then(|t| t.meta_group)
            .and_then(meta_group_name)
            .map(str::to_string)
            .unwrap_or_else(|| {
                let tl = prod.and_then(|t| t.tech_level).unwrap_or(1).clamp(1, 3);
                format!("Tech {}", ["I", "II", "III"][tl as usize - 1])
            });
        let mut e = Entry {
            id: bp._key,
            name: bpt.name.clone(),
            product_id: prod_id,
            product_name: prod.map(|t| t.name.clone()).unwrap_or_default(),
            tab: tab_for(kind, &category).to_string(),
            category,
            group,
            tech,
            market: bpt.market,
            kind: kind.to_string(),
            researchable: bp.activities.contains_key("research_material")
                || bp.activities.contains_key("research_time"),
            market_path: market_path(prod.and_then(|t| t.market_group), &market_groups),
            section: String::new(),
        };
        e.section = section_for(&e);
        out.push(e);
    })
    .map_err(io)?;
    // Names for everything that appears in a recipe.
    let mut items: HashMap<u32, Item> = HashMap::new();
    for id in recipes.iter().flat_map(|r| std::iter::once(r.product_id).chain(r.materials.iter().map(|m| m.0))) {
        items.entry(id).or_insert_with(|| {
            let t = types.get(&id);
            let (group, cat) = t.and_then(|t| t.group_id).and_then(|g| groups.get(&g).cloned()).unwrap_or_default();
            Item {
                name: t.map(|t| t.name.clone()).unwrap_or_else(|| format!("Type {id}")),
                group,
                category: cat.and_then(|c| categories.get(&c).cloned()).unwrap_or_default(),
            }
        });
    }
    report(p, "Done", 5, 5);
    out.sort_by_key(|e| e.name.to_lowercase());
    recipes.sort_by_key(|r| r.blueprint_id);
    Ok(Dataset { entries: out, recipes: Recipes::new(recipes, items), skills, pi, map, dogma })
}

pub fn download_sde(dest: &Path, p: &Progress) -> Result<(), String> {
    let mut resp = crate::net::download()
        .get(SDE_URL)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|e| format!("Download failed. {}", crate::net::describe(&e, "EVE's static data server")))?;
    let total: u64 = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut reader = resp.body_mut().as_reader();
    let mut out = fs::File::create(dest).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("Download interrupted: {e}"))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        done += n as u64;
        report(p, "Downloading game data…", done, total);
    }
    Ok(())
}

/// Runs a build on a background thread. `zip_path = None` downloads the latest SDE first.
pub fn spawn_build(zip_path: Option<PathBuf>, ctx: eframe::egui::Context) -> Progress {
    let progress: Progress = Arc::new(Mutex::new(BuildProgress {
        message: "Starting…".into(),
        ..Default::default()
    }));
    let p = progress.clone();
    std::thread::spawn(move || {
        let result = match zip_path {
                Some(path) => build_dataset(&path, &p),
                None => {
                    let tmp = std::env::temp_dir().join("tetherworks-sde.zip");
                    let r = download_sde(&tmp, &p).and_then(|_| build_dataset(&tmp, &p));
                    let _ = fs::remove_file(&tmp);
                    r
                }
            };
        if let Ok(mut g) = p.lock() {
            g.result = Some(result);
        }
        ctx.request_repaint();
    });
    progress
}

// ----------------------------------------------------------------------------- CSV export

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_dates() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_796_119_200), "20261201-100000");
        assert_eq!(stamp(951_782_400), "20000229-000000"); // leap day
    }

    #[test]
    fn sets_aside_unreadable_files() {
        let dir = std::env::temp_dir().join(format!("tetherworks-test-aside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plans.json");
        // missing: a normal fresh start, nothing set aside
        assert_eq!(load_or_set_aside::<Vec<u32>>(&path), None);
        // readable
        fs::write(&path, "[1,2]").unwrap();
        assert_eq!(load_or_set_aside::<Vec<u32>>(&path), Some(vec![1, 2]));
        // damaged twice: two separate copies, original left in place
        fs::write(&path, "[1,2").unwrap();
        assert_eq!(load_or_set_aside::<Vec<u32>>(&path), None);
        fs::write(&path, "{\"not\":\"a list\"}").unwrap();
        assert_eq!(load_or_set_aside::<Vec<u32>>(&path), None);
        let mut copies: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.starts_with("plans.corrupt-"))
            .collect();
        copies.sort();
        assert_eq!(copies.len(), 2, "{copies:?}");
        let texts: Vec<String> = copies.iter().map(|n| fs::read_to_string(dir.join(n)).unwrap()).collect();
        assert!(texts.contains(&"[1,2".to_string()) && texts.contains(&"{\"not\":\"a list\"}".to_string()));
        assert!(path.exists(), "original kept");
        let notes: Vec<String> = take_set_aside().into_iter().filter(|n| n.starts_with("plans.json → plans.corrupt-")).collect();
        assert_eq!(notes.len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_incomplete_game_data() {
        assert!(check_new_data(4870, 4300, 4870, 4300).is_ok(), "same size");
        assert!(check_new_data(4900, 4350, 4870, 4300).is_ok(), "a patch adding blueprints");
        assert!(check_new_data(4000, 3500, 4870, 4300).is_ok(), "small drop is fine");
        assert!(check_new_data(4870, 4300, 0, 0).is_ok(), "first run");
        assert!(check_new_data(312, 300, 4870, 4300).is_err(), "big drop");
        assert!(check_new_data(3800, 4300, 4870, 4300).is_err(), "blueprints under 80%");
        assert!(check_new_data(4870, 1000, 4870, 4300).is_err(), "recipes under 80%");
        assert!(check_new_data(0, 0, 0, 0).is_err(), "nothing at all, even on a first run");
        let e = check_new_data(312, 300, 4870, 4300).unwrap_err();
        assert!(e.contains("312 blueprints") && e.contains("you have 4870") && e.contains("existing data was kept"));
    }
    #[test]
    fn ship_tree_order() {
        let mut groups = vec!["Titan", "Battleship", "Zzz New Hull", "Frigate", "Interceptor", "Cruiser"];
        groups.sort_by_key(|g| (group_rank("Ship", g), g.to_lowercase()));
        assert_eq!(groups, ["Frigate", "Interceptor", "Cruiser", "Battleship", "Titan", "Zzz New Hull"]);
        let mut frig = vec!["Logistics Frigate", "Covert Ops", "Assault Frigate", "Interceptor", "Electronic Attack Ship"];
        frig.sort_by_key(|g| group_rank("Ship", g));
        assert_eq!(frig, ["Interceptor", "Assault Frigate", "Covert Ops", "Electronic Attack Ship", "Logistics Frigate"]);
        assert_eq!(group_rank("Module", "Anything"), 0);
    }

    #[test]
    fn sections_follow_market_tree() {
        let entry = |category: &str, group: &str, path: &[&str]| Entry {
            id: 1,
            name: String::new(),
            product_id: 1,
            product_name: String::new(),
            tab: String::new(),
            category: category.into(),
            group: group.into(),
            tech: String::new(),
            market: true,
            kind: "manufacturing".into(),
            researchable: true,
            market_path: path.iter().map(|s| s.to_string()).collect(),
            section: String::new(),
        };
        let charges = ["Ammunition & Charges", "Missiles", "Auto-Targeting Missiles", "Light Auto-Targeting"];
        assert_eq!(section_for(&entry("Charge", "Auto-Targeting Missile", &charges)), "Missiles");
        let launcher = ["Ship Equipment", "Turrets & Launchers", "Missile Launchers", "Light Missile Launchers"];
        assert_eq!(section_for(&entry("Module", "Missile Launcher Light", &launcher)), "Missile Launchers");
        // ships keep the hull group; no market path falls back to the item group
        assert_eq!(section_for(&entry("Ship", "Frigate", &["Ships", "Frigates"])), "Frigate");
        assert_eq!(section_for(&entry("Module", "Odd Thing", &[])), "Odd Thing");

        let mut g = HashMap::new();
        g.insert(1, ("Ammunition & Charges".to_string(), None));
        g.insert(2, ("Missiles".to_string(), Some(1)));
        g.insert(3, ("Light Missiles".to_string(), Some(2)));
        assert_eq!(market_path(Some(3), &g), ["Ammunition & Charges", "Missiles", "Light Missiles"]);
        assert!(market_path(None, &g).is_empty());
    }

    #[test]
    fn tabs() {
        assert_eq!(tab_for("manufacturing", "Subsystem"), "Modules");
        assert_eq!(tab_for("reaction", "Material"), "Reactions");
        assert_eq!(tab_for("manufacturing", "Implant"), "Other");
    }
}

#[cfg(test)]
mod build_tests {
    use super::*;
    use std::io::Write;

    /// If CCP renames a field, rows parse as empty: the build "works" but finds nothing, and the
    /// check must reject it so the old data is kept.
    #[test]
    fn renamed_sde_field_is_rejected() {
        let dir = std::env::temp_dir().join(format!("tetherworks-test-sde-mangled-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("sde.zip");
        let mut z = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        let files = [
            ("sde/categories.jsonl", r#"{"_key":6,"name":{"en":"Ship"},"published":true}"#),
            ("sde/groups.jsonl", r#"{"_key":25,"name":{"en":"Frigate"},"categoryID":6,"published":true}"#),
            ("sde/types.jsonl", r#"{"_key":587,"name":{"en":"Rifter"},"groupID":25,"published":true,"portionSize":1}
{"_key":691,"name":{"en":"Rifter Blueprint"},"groupID":105,"published":true,"portionSize":1}"#),
            // "activities" renamed: every blueprint row parses with no activities
            ("sde/blueprints.jsonl", r#"{"_key":691,"maxProductionLimit":10,"activityList":{"manufacturing":{"time":1,"products":[{"typeID":587,"quantity":1}]}}}"#),
        ];
        for (name, body) in files {
            z.start_file(name, opts).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        let data = build_dataset(&path, &Default::default()).unwrap();
        assert!(data.entries.is_empty());
        assert!(check_new_data(data.entries.len(), data.recipes.recipes.len(), 4870, 4300).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn builds_from_sde_layout() {
        let dir = std::env::temp_dir().join("bpo-test-sde");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("sde.zip");
        let mut z = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        let files = [
            ("sde/categories.jsonl", r#"{"_key":6,"name":{"en":"Ship"},"published":true}
{"_key":32,"name":{"en":"Subsystem"},"published":true}
{"_key":4,"name":{"en":"Material"},"published":true}
{"_key":16,"name":{"en":"Skill"},"published":true}"#),
            ("sde/groups.jsonl", r#"{"_key":25,"name":{"en":"Frigate"},"categoryID":6,"published":true}
{"_key":954,"name":{"en":"Defensive Subsystem"},"categoryID":32,"published":true}
{"_key":429,"name":{"en":"Composite"},"categoryID":4,"published":true}
{"_key":1241,"name":{"en":"Planet Management"},"categoryID":16,"published":true}"#),
            ("sde/types.jsonl", r#"{"_key":587,"name":{"en":"Rifter","de":"Rifter"},"groupID":25,"published":true,"metaGroupID":1,"portionSize":1,"marketGroupID":64}
{"_key":691,"name":{"en":"Rifter Blueprint"},"groupID":105,"published":true,"portionSize":1,"marketGroupID":2}
{"_key":100,"name":{"en":"Loki Defensive"},"groupID":954,"published":true,"metaGroupID":14,"portionSize":1}
{"_key":101,"name":{"en":"Loki Defensive Blueprint"},"groupID":105,"published":true,"portionSize":1}
{"_key":200,"name":{"en":"Carbon Fiber"},"groupID":429,"published":true,"portionSize":1}
{"_key":201,"name":{"en":"Carbon Fiber Reaction Formula"},"groupID":1888,"published":true,"portionSize":1,"marketGroupID":3}
{"_key":301,"name":{"en":"Hidden Blueprint"},"groupID":105,"published":false,"portionSize":1}
{"_key":2505,"name":{"en":"Command Center Upgrades"},"groupID":1241,"published":true}
{"_key":2506,"name":{"en":"Unpublished Skill"},"groupID":1241,"published":false}
{"_key":2016,"name":{"en":"Planet (Barren)"},"groupID":7,"published":false}"#),
            ("sde/mapRegions.jsonl", r#"{"_key":10000032,"name":{"en":"Sinq Laison","de":"Sinq Laison"},"constellationIDs":[20000001],"nebulaID":1,"position":{"x":0,"y":0,"z":0}}"#),
            ("sde/mapSolarSystems.jsonl", r#"{"_key":30003490,"name":{"en":"Aere"},"regionID":10000032,"constellationID":20000001,"securityStatus":0.62,"planetIDs":[40221001],"position":{"x":0,"y":0,"z":0},"radius":1}"#),
            ("sde/mapPlanets.jsonl", r#"{"_key":40221001,"solarSystemID":30003490,"celestialIndex":1,"typeID":2016,"orbitID":40221000,"radius":1,"position":{"x":0,"y":0,"z":0},"attributes":{},"statistics":{"density":1.0}}"#),
            ("sde/blueprints.jsonl", r#"{"_key":691,"maxProductionLimit":10,"activities":{"manufacturing":{"time":1,"products":[{"typeID":587,"quantity":1}],"materials":[{"typeID":34,"quantity":10}]},"research_material":{"time":1},"research_time":{"time":1},"copying":{"time":1}}}
{"_key":101,"maxProductionLimit":1,"activities":{"manufacturing":{"time":1,"products":[{"typeID":100,"quantity":1}]}}}
{"_key":201,"maxProductionLimit":1,"activities":{"reaction":{"time":1,"products":[{"typeID":200,"quantity":200}],"materials":[],"skills":[]}}}
{"_key":301,"maxProductionLimit":1,"activities":{"manufacturing":{"time":1,"products":[{"typeID":587,"quantity":1}]}}}"#),
        ];
        for (name, body) in files {
            z.start_file(name, opts).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        let p: Progress = Default::default();
        let data = build_dataset(&path, &p).unwrap();
        assert_eq!(data.skills, [SkillType { id: 2505, name: "Command Center Upgrades".into() }], "published skills only");
        let aere = &data.map.systems[0];
        assert_eq!((aere.name.as_str(), aere.region.as_str(), aere.planets[0].kind.as_str()), ("Aere", "Sinq Laison", "Barren"), "map read from the SDE layout");
        let out = data.entries;
        let names: Vec<_> = out.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Carbon Fiber Reaction Formula", "Loki Defensive Blueprint", "Rifter Blueprint"]);
        let rifter = &out[2];
        assert_eq!((rifter.tab.as_str(), rifter.group.as_str(), rifter.tech.as_str()), ("Ships", "Frigate", "Tech I"));
        assert!(rifter.market && rifter.researchable);
        let loki = &out[1];
        assert_eq!((loki.tab.as_str(), loki.tech.as_str()), ("Modules", "Tech III"));
        assert!(!loki.market && !loki.researchable);
        assert_eq!(out[0].tab, "Reactions");

        // recipes: published blueprints only, with materials, output per run and time
        let r = &data.recipes;
        assert_eq!(r.recipes.len(), 3);
        let rifter = r.for_product(587).unwrap();
        assert_eq!((rifter.blueprint_id, rifter.activity, rifter.product_qty, rifter.materials.as_slice()), (691, RecipeActivity::Manufacturing, 1, &[(34, 10)][..]));
        let fiber = r.for_product(200).unwrap();
        assert_eq!((fiber.activity, fiber.product_qty), (RecipeActivity::Reaction, 200));
        assert_eq!(r.name(587), "Rifter");
        assert_eq!(r.items[&200].group, "Composite");
        assert_eq!(r.name(34), "Type 34", "a material missing from types.jsonl still gets a name");
    }
}
