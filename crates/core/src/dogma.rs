//! The Fleet Planner's dogma engine: works out mining numbers (cycle time, yield, crits, residue,
//! bursts, drones, holds, how many modules of a kind can run) from EVE's own rules in the game data.
//!
//! Resilience rule 1: no game numbers live here. The game data holds every attribute, every effect
//! and how each effect changes other items (`modifierInfo`); this file only knows how those rules
//! combine (the operations, their order and stacking penalties), plus the *names* of the mining
//! attributes it reports. Checked against the live game on 2026-12-05 (see the tests and
//! `claude/fleet-dogma-prototype.md`): a Hulk's strip miners, a Porpoise's bursts with the core on
//! and off, a mining crystal, mining drones and a gas scoop, all exact.
//!
//! The data is trimmed to what can affect a mining attribute (`dogma.json`, about 0.5 MB).

use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub const DOGMA_FILE: &str = "dogma.json";

/// Attributes the Fleet Planner reads or needs to follow, by their game-data names. Everything that
/// can change one of these (and, in turn, whatever changes those) is kept when the data is trimmed.
pub const MINING_ATTRS: &[&str] = &[
    "duration",
    "miningAmount",
    "maxRange",
    "capacitorNeed",
    "miningCritChance",
    "miningCritBonusYield",
    "miningWasteProbability",
    "miningWastedVolumeMultiplier",
    "maxGroupActive",
    "maxGroupOnline",
    "generalMiningHoldCapacity",
    "fleetHangarCapacity",
    "capacity",
    "specializationAsteroidTypeList",
    "compressibleItemsTypeList",
    "specializationAsteroidYieldMultiplier",
    "specializationAsteroidDurationMultiplier",
    "specializationCrystalMiningWasteProbabilityBonus",
    "specializationCrystalMiningWastedVolumeMultiplierBonus",
    "warfareBuff1ID",
    "warfareBuff2ID",
    "warfareBuff3ID",
    "warfareBuff4ID",
    "warfareBuff1Value",
    "warfareBuff2Value",
    "warfareBuff3Value",
    "warfareBuff4Value",
    "warfareBuff1Multiplier",
    "warfareBuff2Multiplier",
    "warfareBuff3Multiplier",
    "warfareBuff4Multiplier",
    "skillLevel",
    "hiSlots",
    "medSlots",
    "lowSlots",
    "rigSlots",
    "maxSubSystems",
    "chargeGroup1",
    "chargeGroup2",
    "chargeGroup3",
    "chargeGroup4",
    "chargeGroup5",
    "chargeSize",
    "requiredSkill1",
    "requiredSkill2",
    "requiredSkill3",
    "requiredSkill4",
    "requiredSkill5",
    "requiredSkill6",
    "requiredSkill1Level",
    "requiredSkill2Level",
    "requiredSkill3Level",
    "requiredSkill4Level",
    "requiredSkill5Level",
    "requiredSkill6Level",
    "implantness",
];

/// Item categories kept (by name): everything that can be fitted, loaded, launched, plugged in or trained.
pub const KEPT_CATEGORIES: &[&str] = &["Ship", "Module", "Charge", "Drone", "Skill", "Implant"];

const REQUIRED_SKILLS: [&str; 6] = ["requiredSkill1", "requiredSkill2", "requiredSkill3", "requiredSkill4", "requiredSkill5", "requiredSkill6"];
const BUFF_IDS: [&str; 4] = ["warfareBuff1ID", "warfareBuff2ID", "warfareBuff3ID", "warfareBuff4ID"];
const BUFF_VALUES: [&str; 4] = ["warfareBuff1Value", "warfareBuff2Value", "warfareBuff3Value", "warfareBuff4Value"];

// ----------------------------------------------------------------------------- data

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DogmaData {
    pub attrs: HashMap<u32, AttrInfo>,
    pub effects: HashMap<u32, EffectInfo>,
    pub types: HashMap<u32, TypeInfo>,
    /// Command burst effects (`dbuffCollections`).
    pub buffs: HashMap<u32, BuffInfo>,
    /// Type lists the kept types point at (crystal targets, compressor coverage), already resolved to type IDs.
    pub type_lists: HashMap<u32, TypeList>,
    /// Raw ore / ice / gas → its compressed form.
    pub compressed: HashMap<u32, u32>,
    /// Ore / ice / gas volumes (m³ per unit), raw and compressed.
    pub volumes: HashMap<u32, f64>,
    /// Category names by ID (for "is this a skill / drone …").
    pub categories: HashMap<u32, String>,
    /// Group names by ID (for showing what a module is).
    pub groups: HashMap<u32, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AttrInfo {
    pub name: String,
    pub default: f64,
    pub stackable: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EffectInfo {
    pub name: String,
    /// The game's effect category: 0 passive, 1 active, 2 target, 4 online, 5 overload, …
    pub category: u8,
    pub mods: Vec<Modifier>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Func {
    Item,
    Location,
    LocationGroup,
    LocationSkill,
    OwnerSkill,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Domain {
    Item,
    Ship,
    Char,
    Other,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Modifier {
    pub func: Func,
    pub domain: Domain,
    pub modified: u32,
    pub modifying: u32,
    pub op: i8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<u32>,
    /// −1 = the skill that carries the effect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TypeInfo {
    pub name: String,
    pub group: u32,
    pub category: u32,
    pub attrs: Vec<(u32, f64)>,
    pub effects: Vec<u32>,
    /// Which rack a module fits in (from its slot effect), if it's a module.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<Slot>,
}

/// A ship's racks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Slot {
    High,
    Medium,
    Low,
    Rig,
    Subsystem,
}

impl Slot {
    pub const ALL: [Slot; 5] = [Slot::High, Slot::Medium, Slot::Low, Slot::Rig, Slot::Subsystem];

    pub fn label(self) -> &'static str {
        match self {
            Slot::High => "High slots",
            Slot::Medium => "Medium slots",
            Slot::Low => "Low slots",
            Slot::Rig => "Rigs",
            Slot::Subsystem => "Subsystems",
        }
    }

    /// The effect (by name) that puts a module in this rack, and the ship attribute (by name) that says how many.
    fn effect(self) -> &'static str {
        match self {
            Slot::High => "hiPower",
            Slot::Medium => "medPower",
            Slot::Low => "loPower",
            Slot::Rig => "rigSlot",
            Slot::Subsystem => "subSystem",
        }
    }

    pub fn count_attr(self) -> &'static str {
        match self {
            Slot::High => "hiSlots",
            Slot::Medium => "medSlots",
            Slot::Low => "lowSlots",
            Slot::Rig => "rigSlots",
            Slot::Subsystem => "maxSubSystems",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Aggregate {
    Maximum,
    Minimum,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BuffInfo {
    pub name: String,
    pub aggregate: Aggregate,
    pub op: i8,
    /// Ship attributes it changes.
    #[serde(default)]
    pub item: Vec<u32>,
    /// Attributes of everything fitted.
    #[serde(default)]
    pub location: Vec<u32>,
    /// (attribute, group): fitted items of a group.
    #[serde(default)]
    pub location_group: Vec<(u32, u32)>,
    /// (attribute, skill): fitted items that need a skill.
    #[serde(default)]
    pub location_skill: Vec<(u32, u32)>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TypeList {
    pub name: String,
    pub types: Vec<u32>,
}

impl DogmaData {
    pub fn load(dir: &Path) -> Self {
        std::fs::read_to_string(dir.join(DOGMA_FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
    }

    /// An attribute's ID by its game-data name.
    pub fn attr(&self, name: &str) -> Option<u32> {
        self.attrs.iter().find(|(_, a)| a.name == name).map(|(&id, _)| id)
    }

    pub fn type_by_name(&self, name: &str) -> Option<u32> {
        let name = name.trim();
        self.types.iter().find(|(_, t)| t.name.eq_ignore_ascii_case(name)).map(|(&id, _)| id)
    }

    pub fn name(&self, id: u32) -> String {
        self.types.get(&id).map_or_else(|| format!("Type {id}"), |t| t.name.clone())
    }

    pub fn category_name(&self, type_id: u32) -> &str {
        self.types.get(&type_id).and_then(|t| self.categories.get(&t.category)).map_or("", String::as_str)
    }

    /// Every skill in the data.
    pub fn skills(&self) -> impl Iterator<Item = u32> + '_ {
        self.types.iter().filter(|(_, t)| self.categories.get(&t.category).is_some_and(|c| c == "Skill")).map(|(&id, _)| id)
    }

    /// A pilot with every skill at `level`.
    pub fn pilot_all(&self, level: u8) -> Pilot {
        Pilot { skills: self.skills().map(|s| (s, level)).collect(), implants: vec![] }
    }

    pub fn group_name(&self, type_id: u32) -> &str {
        self.types.get(&type_id).and_then(|t| self.groups.get(&t.group)).map_or("", String::as_str)
    }

    pub fn slot(&self, type_id: u32) -> Option<Slot> {
        self.types.get(&type_id).and_then(|t| t.slot)
    }

    pub fn in_category(&self, type_id: u32, category: &str) -> bool {
        self.category_name(type_id) == category
    }

    /// An item's own value for an attribute (by name), before anything changes it.
    pub fn base(&self, type_id: u32, attr: &str) -> Option<f64> {
        let a = self.attr(attr)?;
        self.types.get(&type_id)?.attrs.iter().find(|(id, _)| *id == a).map(|(_, v)| *v)
    }

    /// Every item in a category (by name), sorted by name.
    pub fn of_category(&self, category: &str) -> Vec<u32> {
        let mut v: Vec<u32> = self.types.keys().copied().filter(|&t| self.in_category(t, category)).collect();
        v.sort_by_cached_key(|t| self.name(*t).to_lowercase());
        v
    }

    /// Charges a module can load (crystals, burst charges…): its `chargeGroupN` groups, and its charge size if it has one.
    pub fn charges_for(&self, module: u32) -> Vec<u32> {
        let groups: Vec<u32> = (1..=5).filter_map(|n| self.base(module, &format!("chargeGroup{n}"))).map(|g| g as u32).filter(|g| *g > 0).collect();
        if groups.is_empty() {
            return vec![];
        }
        let size = self.base(module, "chargeSize");
        let mut v: Vec<u32> = self
            .types
            .iter()
            .filter(|(id, t)| groups.contains(&t.group) && (size.is_none() || self.base(**id, "chargeSize").is_none_or(|s| Some(s) == size)))
            .map(|(&id, _)| id)
            .collect();
        v.sort_by_cached_key(|t| self.name(*t).to_lowercase());
        v
    }

    /// An implant's slot (1–10), from `implantness`.
    pub fn implant_slot(&self, type_id: u32) -> Option<u8> {
        self.base(type_id, "implantness").filter(|v| (1.0..=10.0).contains(v)).map(|v| v as u8)
    }

    /// The skills an item needs (its own requiredSkill1–6 at their levels), as (skill, level). Game data
    /// saved before the levels were kept has only the skills: those count as level I.
    pub fn required_skills(&self, type_id: u32) -> Vec<(u32, u8)> {
        (1..=6)
            .filter_map(|n| {
                let skill = self.base(type_id, &format!("requiredSkill{n}"))? as u32;
                let level = self.base(type_id, &format!("requiredSkill{n}Level")).unwrap_or(1.0).clamp(1.0, 5.0) as u8;
                (skill > 0).then_some((skill, level))
            })
            .collect()
    }

    /// What a pilot lacks to use an item: (skill, level needed, level trained).
    pub fn missing_skills(&self, type_id: u32, pilot: &Pilot) -> Vec<(u32, u8, u8)> {
        self.required_skills(type_id)
            .into_iter()
            .filter_map(|(s, need)| {
                let has = pilot.skills.get(&s).copied().unwrap_or(0);
                (has < need).then_some((s, need, has))
            })
            .collect()
    }

    /// m³ per unit after compression ÷ before, for a raw ore/ice/gas (None if it can't be compressed).
    pub fn compression_ratio(&self, raw: u32) -> Option<f64> {
        let c = self.compressed.get(&raw)?;
        let (v, cv) = (*self.volumes.get(&raw)?, *self.volumes.get(c)?);
        (v > 0.0).then_some(cv / v)
    }
}

/// Keep the old dogma data if a new build looks broken (resilience rule 2).
pub fn check_new(new: &DogmaData, current: &DogmaData) -> Result<(), String> {
    let (n, c) = (new.types.len(), current.types.len());
    if n == 0 || n * 5 < c * 4 {
        return Err(format!("The new mining data looks incomplete ({n} item types, you have {c}), so it was kept as it was."));
    }
    Ok(())
}

// ----------------------------------------------------------------------------- building from the SDE

/// Collects the SDE files line by line, then trims them to what mining needs ([`Builder::finish`]).
#[derive(Default)]
pub struct Builder {
    /// Every type: (name, group, category, published, volume, capacity). Cargo capacity lives on the type, not in
    /// its dogma, so [`Builder::finish`] gives it to the `capacity` attribute.
    pub types: HashMap<u32, (String, u32, u32, bool, f64, f64)>,
    pub categories: HashMap<u32, String>,
    pub groups: HashMap<u32, String>,
    attrs: HashMap<u32, AttrInfo>,
    effects: HashMap<u32, EffectInfo>,
    type_dogma: HashMap<u32, TypeDogma>,
    buffs: HashMap<u32, BuffInfo>,
    lists: HashMap<u32, RawList>,
    compressed: HashMap<u32, u32>,
}

/// A type's raw dogma: (attribute, value) pairs and effect IDs.
type TypeDogma = (Vec<(u32, f64)>, Vec<u32>);

#[derive(Default, Deserialize)]
#[allow(non_snake_case)]
struct RawList {
    #[serde(default)]
    name: String,
    #[serde(default)]
    displayName: Option<crate::gamedata::Name>,
    #[serde(default)]
    includedTypeIDs: Vec<u32>,
    #[serde(default)]
    includedGroupIDs: Vec<u32>,
    #[serde(default)]
    includedCategoryIDs: Vec<u32>,
    #[serde(default)]
    excludedTypeIDs: Vec<u32>,
    #[serde(default)]
    excludedGroupIDs: Vec<u32>,
    #[serde(default)]
    excludedCategoryIDs: Vec<u32>,
}

fn op_from_name(name: &str) -> Option<i8> {
    Some(match name {
        "PreAssignment" | "PreAssign" => -1,
        "PreMul" => 0,
        "PreDiv" => 1,
        "ModAdd" => 2,
        "ModSub" => 3,
        "PostMul" => 4,
        "PostDiv" => 5,
        "PostPercent" => 6,
        "PostAssignment" | "PostAssign" => 7,
        _ => return None,
    })
}

impl Builder {
    pub fn attr_line(&mut self, l: &str) {
        #[derive(Deserialize)]
        #[allow(non_snake_case)]
        struct Row {
            _key: u32,
            name: String,
            #[serde(default)]
            defaultValue: f64,
            #[serde(default = "yes")]
            stackable: bool,
        }
        fn yes() -> bool {
            true
        }
        if let Ok(r) = serde_json::from_str::<Row>(l) {
            self.attrs.insert(r._key, AttrInfo { name: r.name, default: r.defaultValue, stackable: r.stackable });
        }
    }

    pub fn effect_line(&mut self, l: &str) {
        #[derive(Deserialize)]
        #[allow(non_snake_case)]
        struct Row {
            _key: u32,
            #[serde(default)]
            name: String,
            #[serde(default)]
            effectCategoryID: u8,
            #[serde(default)]
            modifierInfo: Option<Vec<ModRow>>,
        }
        #[derive(Deserialize)]
        #[allow(non_snake_case)]
        struct ModRow {
            func: String,
            #[serde(default)]
            domain: Option<String>,
            #[serde(default)]
            modifiedAttributeID: Option<u32>,
            #[serde(default)]
            modifyingAttributeID: Option<u32>,
            #[serde(default)]
            operation: Option<i8>,
            #[serde(default)]
            groupID: Option<u32>,
            #[serde(default)]
            skillTypeID: Option<i64>,
        }
        let Ok(r) = serde_json::from_str::<Row>(l) else { return };
        let mods = r
            .modifierInfo
            .unwrap_or_default()
            .into_iter()
            .filter_map(|m| {
                let func = match m.func.as_str() {
                    "ItemModifier" => Func::Item,
                    "LocationModifier" => Func::Location,
                    "LocationGroupModifier" => Func::LocationGroup,
                    "LocationRequiredSkillModifier" => Func::LocationSkill,
                    "OwnerRequiredSkillModifier" => Func::OwnerSkill,
                    _ => return None, // EffectStopper and anything new: ignored (rule 3)
                };
                let domain = match m.domain.as_deref() {
                    Some("itemID") => Domain::Item,
                    Some("shipID") => Domain::Ship,
                    Some("charID") => Domain::Char,
                    Some("otherID") => Domain::Other,
                    _ => return None,
                };
                let op = m.operation?;
                if !(-1..=7).contains(&op) {
                    return None;
                }
                Some(Modifier {
                    func,
                    domain,
                    modified: m.modifiedAttributeID?,
                    modifying: m.modifyingAttributeID?,
                    op,
                    group: m.groupID,
                    skill: m.skillTypeID,
                })
            })
            .collect();
        self.effects.insert(r._key, EffectInfo { name: r.name, category: r.effectCategoryID, mods });
    }

    pub fn type_dogma_line(&mut self, l: &str) {
        #[derive(Deserialize)]
        #[allow(non_snake_case)]
        struct Row {
            _key: u32,
            #[serde(default)]
            dogmaAttributes: Vec<AV>,
            #[serde(default)]
            dogmaEffects: Vec<EV>,
        }
        #[derive(Deserialize)]
        #[allow(non_snake_case)]
        struct AV {
            attributeID: u32,
            value: f64,
        }
        #[derive(Deserialize)]
        #[allow(non_snake_case)]
        struct EV {
            effectID: u32,
        }
        if let Ok(r) = serde_json::from_str::<Row>(l) {
            self.type_dogma.insert(
                r._key,
                (r.dogmaAttributes.into_iter().map(|a| (a.attributeID, a.value)).collect(), r.dogmaEffects.into_iter().map(|e| e.effectID).collect()),
            );
        }
    }

    pub fn buff_line(&mut self, l: &str) {
        #[derive(Deserialize)]
        #[allow(non_snake_case)]
        struct Row {
            _key: u32,
            #[serde(default)]
            aggregateMode: String,
            #[serde(default)]
            operationName: String,
            #[serde(default)]
            developerDescription: String,
            #[serde(default)]
            itemModifiers: Vec<IM>,
            #[serde(default)]
            locationModifiers: Vec<IM>,
            #[serde(default)]
            locationGroupModifiers: Vec<GM>,
            #[serde(default)]
            locationRequiredSkillModifiers: Vec<SM>,
        }
        #[derive(Deserialize)]
        #[allow(non_snake_case)]
        struct IM {
            dogmaAttributeID: u32,
        }
        #[derive(Deserialize)]
        #[allow(non_snake_case)]
        struct GM {
            dogmaAttributeID: u32,
            groupID: u32,
        }
        #[derive(Deserialize)]
        #[allow(non_snake_case)]
        struct SM {
            dogmaAttributeID: u32,
            skillID: u32,
        }
        let Ok(r) = serde_json::from_str::<Row>(l) else { return };
        let aggregate = match r.aggregateMode.as_str() {
            "Maximum" => Aggregate::Maximum,
            "Minimum" => Aggregate::Minimum,
            _ => return,
        };
        let Some(op) = op_from_name(&r.operationName) else { return };
        self.buffs.insert(
            r._key,
            BuffInfo {
                name: r.developerDescription,
                aggregate,
                op,
                item: r.itemModifiers.iter().map(|m| m.dogmaAttributeID).collect(),
                location: r.locationModifiers.iter().map(|m| m.dogmaAttributeID).collect(),
                location_group: r.locationGroupModifiers.iter().map(|m| (m.dogmaAttributeID, m.groupID)).collect(),
                location_skill: r.locationRequiredSkillModifiers.iter().map(|m| (m.dogmaAttributeID, m.skillID)).collect(),
            },
        );
    }

    pub fn type_list_line(&mut self, l: &str) {
        #[derive(Deserialize)]
        struct Row {
            _key: u32,
            #[serde(flatten)]
            list: RawList,
        }
        if let Ok(r) = serde_json::from_str::<Row>(l) {
            self.lists.insert(r._key, r.list);
        }
    }

    pub fn compressible_line(&mut self, l: &str) {
        #[derive(Deserialize)]
        #[allow(non_snake_case)]
        struct Row {
            _key: u32,
            compressedTypeID: u32,
        }
        if let Ok(r) = serde_json::from_str::<Row>(l) {
            self.compressed.insert(r._key, r.compressedTypeID);
        }
    }

    fn resolve(&self, list: &RawList) -> Vec<u32> {
        // CCP's order: categories, then groups, then types; each "excluded" removes from what came before
        let mut out: HashSet<u32> = HashSet::new();
        for (&id, t) in &self.types {
            if list.includedCategoryIDs.contains(&t.2) && !list.excludedCategoryIDs.contains(&t.2) {
                out.insert(id);
            }
        }
        for (&id, t) in &self.types {
            if list.includedGroupIDs.contains(&t.1) {
                out.insert(id);
            }
        }
        out.retain(|id| !list.excludedGroupIDs.contains(&self.types[id].1));
        out.extend(list.includedTypeIDs.iter().copied());
        out.retain(|id| !list.excludedTypeIDs.contains(id));
        let mut v: Vec<u32> = out.into_iter().collect();
        v.sort_unstable();
        v
    }

    /// Trims everything to what can affect a mining attribute.
    pub fn finish(self) -> DogmaData {
        let id_of = |name: &str| self.attrs.iter().find(|(_, a)| a.name == name).map(|(&id, _)| id);
        let mut need: HashSet<u32> = MINING_ATTRS.iter().filter_map(|n| id_of(n)).collect();
        // effects by the attribute they change
        let mut by_target: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
        for (&eid, e) in &self.effects {
            for m in &e.mods {
                by_target.entry(m.modified).or_default().push((eid, m.modifying));
            }
        }
        for b in self.buffs.values() {
            need.extend(b.item.iter().chain(&b.location).copied());
            need.extend(b.location_group.iter().chain(&b.location_skill).map(|x| x.0));
        }
        let mut frontier: Vec<u32> = need.iter().copied().collect();
        while let Some(a) = frontier.pop() {
            for &(_, m) in by_target.get(&a).into_iter().flatten() {
                if need.insert(m) {
                    frontier.push(m);
                }
            }
        }
        let capacity_attr = id_of("capacity");
        let kept_cats: HashSet<u32> = self.categories.iter().filter(|(_, n)| KEPT_CATEGORIES.contains(&n.as_str())).map(|(&id, _)| id).collect();
        let mut types = HashMap::new();
        let mut used_effects: HashSet<u32> = HashSet::new();
        let slot_effects: Vec<(Slot, u32)> =
            Slot::ALL.iter().filter_map(|s| self.effects.iter().find(|(_, e)| e.name == s.effect()).map(|(&id, _)| (*s, id))).collect();
        let none: TypeDogma = (vec![], vec![]);
        for (&id, (name, group, cat, published, ..)) in &self.types {
            if !published || !kept_cats.contains(cat) {
                continue;
            }
            let (attrs, effects) = self.type_dogma.get(&id).unwrap_or(&none);
            let slot = slot_effects.iter().find(|(_, e)| effects.contains(e)).map(|(s, _)| *s);
            let mut attrs: Vec<(u32, f64)> = attrs.iter().filter(|(a, _)| need.contains(a)).copied().collect();
            let capacity = self.types[&id].5;
            if let Some(cap) = capacity_attr.filter(|_| capacity > 0.0)
                && !attrs.iter().any(|(a, _)| *a == cap)
            {
                attrs.push((cap, capacity));
            }
            let effects: Vec<u32> =
                effects.iter().filter(|e| self.effects.get(e).is_some_and(|e| e.mods.iter().any(|m| need.contains(&m.modified)))).copied().collect();
            used_effects.extend(&effects);
            // every item is kept, with or without mining rules, so a pasted fit always reads in full
            types.insert(id, TypeInfo { name: name.clone(), group: *group, category: *cat, attrs, effects, slot });
        }
        let effects = used_effects
            .iter()
            .map(|id| {
                let e = &self.effects[id];
                (*id, EffectInfo { name: e.name.clone(), category: e.category, mods: e.mods.iter().filter(|m| need.contains(&m.modified)).cloned().collect() })
            })
            .collect();
        let mut attrs: HashMap<u32, AttrInfo> = self.attrs.iter().filter(|(id, _)| need.contains(id)).map(|(&id, a)| (id, a.clone())).collect();
        // keep the names the engine looks up even if nothing uses them yet
        for n in MINING_ATTRS {
            if let Some(id) = id_of(n) {
                attrs.entry(id).or_insert_with(|| self.attrs[&id].clone());
            }
        }
        // type lists the kept types point at
        let list_attrs: Vec<u32> = ["specializationAsteroidTypeList", "compressibleItemsTypeList"].iter().filter_map(|n| id_of(n)).collect();
        let mut type_lists = HashMap::new();
        for t in types.values() {
            for (a, v) in &t.attrs {
                if list_attrs.contains(a) {
                    let lid = *v as u32;
                    if let Some(raw) = self.lists.get(&lid) {
                        type_lists.entry(lid).or_insert_with(|| TypeList {
                            name: raw.displayName.clone().map(crate::gamedata::Name::en).filter(|n| !n.is_empty()).unwrap_or_else(|| raw.name.clone()),
                            types: self.resolve(raw),
                        });
                    }
                }
            }
        }
        let mut volumes = HashMap::new();
        for (&raw, &c) in &self.compressed {
            for id in [raw, c] {
                if let Some(t) = self.types.get(&id) {
                    volumes.insert(id, t.4);
                }
            }
        }
        for l in type_lists.values() {
            for id in &l.types {
                if let Some(t) = self.types.get(id) {
                    volumes.insert(*id, t.4);
                }
            }
        }
        // names of ores, ice and gas (in the lists, raw and compressed), so the planner can show them
        let named: Vec<u32> = type_lists.values().flat_map(|l| l.types.iter().copied()).chain(self.compressed.iter().flat_map(|(a, b)| [*a, *b])).collect();
        {
            for id in &named {
                if let Some((name, group, cat, ..)) = self.types.get(id) {
                    types.entry(*id).or_insert_with(|| TypeInfo { name: name.clone(), group: *group, category: *cat, attrs: vec![], effects: vec![], slot: None });
                }
            }
        }
        let categories = self.categories.clone();
        let used_groups: HashSet<u32> = types.values().map(|t| t.group).collect();
        let groups = self.groups.iter().filter(|(g, _)| used_groups.contains(g)).map(|(&g, n)| (g, n.clone())).collect();
        DogmaData { attrs, effects, types, buffs: self.buffs, type_lists, compressed: self.compressed, volumes, categories, groups }
    }
}

// ----------------------------------------------------------------------------- the engine

/// A pilot's trained skills (missing = untrained) and the implants in their head.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pilot {
    pub skills: HashMap<u32, u8>,
    /// Implant type IDs. Tools put these in the fit (`Fit::implants`) when the pilot flies it.
    pub implants: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Module {
    pub type_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub charge: Option<u32>,
    /// Off = only its passive and online effects count (an Industrial Core switched off, say).
    #[serde(default = "yes")]
    pub active: bool,
}

fn yes() -> bool {
    true
}

impl Module {
    pub fn new(type_id: u32) -> Self {
        Module { type_id, charge: None, active: true }
    }
    pub fn with_charge(type_id: u32, charge: u32) -> Self {
        Module { type_id, charge: Some(charge), active: true }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Fit {
    pub ship: u32,
    pub modules: Vec<Module>,
    #[serde(default)]
    pub drones: Vec<u32>,
    #[serde(default)]
    pub implants: Vec<u32>,
}

/// A burst effect reaching a ship: which one, and how strong (already the strongest in the fleet).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Buff {
    pub id: u32,
    pub value: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ship,
    Module,
    Charge,
    Drone,
    Implant,
    Skill,
    Char,
    Buff,
}

/// Where a change to an attribute came from (for "show the working").
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    Item(usize, u32),
    Value(f64),
}

#[derive(Clone, Debug)]
struct Applied {
    attr: u32,
    op: i8,
    src: Source,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub type_id: u32,
    pub kind: Kind,
    base: HashMap<u32, f64>,
    mods: Vec<Applied>,
    group: u32,
    reqs: Vec<u32>,
    /// A module's charge, or a charge's module.
    other: Option<usize>,
}

/// A worked-out fit: ask it for any attribute of any item.
pub struct Calc<'a> {
    pub data: &'a DogmaData,
    pub items: Vec<Item>,
    pub ship: usize,
    /// Items of the fitted modules, in fit order.
    pub modules: Vec<usize>,
    pub drones: Vec<usize>,
    cache: RefCell<HashMap<(usize, u32), f64>>,
    busy: RefCell<HashSet<(usize, u32)>>,
    skill_level: Option<u32>,
}

impl<'a> Calc<'a> {
    pub fn new(data: &'a DogmaData, fit: &Fit, pilot: &Pilot, buffs: &[Buff]) -> Self {
        let skill_level = data.attr("skillLevel");
        let req_ids: Vec<u32> = REQUIRED_SKILLS.iter().filter_map(|n| data.attr(n)).collect();
        let mut items: Vec<Item> = Vec::new();
        let add = |items: &mut Vec<Item>, type_id: u32, kind: Kind| -> usize {
            let t = data.types.get(&type_id);
            let base: HashMap<u32, f64> = t.map(|t| t.attrs.iter().copied().collect()).unwrap_or_default();
            let reqs = req_ids.iter().filter_map(|a| base.get(a)).map(|v| *v as u32).filter(|v| *v > 0).collect();
            items.push(Item { type_id, kind, base, mods: vec![], group: t.map_or(0, |t| t.group), reqs, other: None });
            items.len() - 1
        };
        let ship = add(&mut items, fit.ship, Kind::Ship);
        let mut modules = Vec::new();
        let mut active = Vec::new();
        for m in &fit.modules {
            let i = add(&mut items, m.type_id, Kind::Module);
            modules.push(i);
            active.push((i, m.active));
            if let Some(c) = m.charge {
                let ci = add(&mut items, c, Kind::Charge);
                items[i].other = Some(ci);
                items[ci].other = Some(i);
                active.push((ci, true));
            }
        }
        let drones: Vec<usize> = fit.drones.iter().map(|&d| add(&mut items, d, Kind::Drone)).collect();
        for &imp in &fit.implants {
            add(&mut items, imp, Kind::Implant);
        }
        let char_item = add(&mut items, 0, Kind::Char);
        for (&s, &lvl) in &pilot.skills {
            let i = add(&mut items, s, Kind::Skill);
            if let Some(sl) = skill_level {
                items[i].base.insert(sl, lvl as f64);
            }
        }
        let is_active = |i: usize| active.iter().find(|(x, _)| *x == i).is_none_or(|(_, a)| *a);
        let fitted: Vec<usize> = std::iter::once(ship).chain(modules.iter().copied()).collect();
        let owned: Vec<usize> = items.iter().enumerate().filter(|(_, it)| matches!(it.kind, Kind::Drone | Kind::Charge)).map(|(i, _)| i).collect();

        let mut adds: Vec<(usize, Applied)> = Vec::new();
        for src in 0..items.len() {
            let Some(t) = data.types.get(&items[src].type_id) else { continue };
            for eid in &t.effects {
                let Some(e) = data.effects.get(eid) else { continue };
                // target, overload and other special effects don't apply to a planned fit
                if matches!(e.category, 2 | 3 | 5 | 6 | 7) {
                    continue;
                }
                if e.category == 1 && !is_active(src) {
                    continue;
                }
                for m in &e.mods {
                    let targets: Vec<usize> = match m.func {
                        Func::Item => match m.domain {
                            Domain::Item => vec![src],
                            Domain::Ship => vec![ship],
                            Domain::Char => vec![char_item],
                            Domain::Other => items[src].other.into_iter().collect(),
                        },
                        Func::Location => modules.clone(),
                        Func::LocationGroup => modules.iter().copied().filter(|&i| Some(items[i].group) == m.group).collect(),
                        Func::LocationSkill | Func::OwnerSkill => {
                            let sk = match m.skill {
                                Some(-1) => items[src].type_id,
                                Some(s) if s > 0 => s as u32,
                                _ => continue,
                            };
                            let pool = if m.func == Func::LocationSkill { &fitted } else { &owned };
                            pool.iter().copied().filter(|&i| items[i].reqs.contains(&sk)).collect()
                        }
                    };
                    for t in targets {
                        adds.push((t, Applied { attr: m.modified, op: m.op, src: Source::Item(src, m.modifying) }));
                    }
                }
            }
        }
        for b in buffs {
            let Some(info) = data.buffs.get(&b.id) else { continue };
            let src = Source::Value(b.value);
            for &a in &info.item {
                adds.push((ship, Applied { attr: a, op: info.op, src }));
            }
            for &a in &info.location {
                for &i in &modules {
                    adds.push((i, Applied { attr: a, op: info.op, src }));
                }
            }
            for &(a, g) in &info.location_group {
                for &i in modules.iter().filter(|&&i| items[i].group == g) {
                    adds.push((i, Applied { attr: a, op: info.op, src }));
                }
            }
            for &(a, s) in &info.location_skill {
                for &i in fitted.iter().filter(|&&i| items[i].reqs.contains(&s)) {
                    adds.push((i, Applied { attr: a, op: info.op, src }));
                }
            }
        }
        for (t, a) in adds {
            items[t].mods.push(a);
        }
        Calc { data, items, ship, modules, drones, cache: RefCell::new(HashMap::new()), busy: RefCell::new(HashSet::new()), skill_level }
    }

    /// An attribute of an item, with every change applied.
    pub fn value(&self, item: usize, attr: u32) -> f64 {
        if let Some(v) = self.cache.borrow().get(&(item, attr)) {
            return *v;
        }
        let it = &self.items[item];
        let info = self.data.attrs.get(&attr);
        let mut v = it.base.get(&attr).copied().unwrap_or_else(|| info.map_or(0.0, |a| a.default));
        // a skill's level is the pilot's, whatever the skill's own effects say
        if it.kind == Kind::Skill && Some(attr) == self.skill_level {
            return v;
        }
        // a loop in the data: use the unmodified value rather than recurse forever
        if !self.busy.borrow_mut().insert((item, attr)) {
            return v;
        }
        let stackable = info.is_none_or(|a| a.stackable);
        let mods: Vec<(i8, Kind, f64)> = it
            .mods
            .iter()
            .filter(|m| m.attr == attr)
            .map(|m| match m.src {
                Source::Item(i, a) => (m.op, self.items[i].kind, self.value(i, a)),
                Source::Value(x) => (m.op, Kind::Buff, x),
            })
            .collect();
        for op in -1..=7i8 {
            let group: Vec<(Kind, f64)> = mods.iter().filter(|m| m.0 == op).map(|m| (m.1, m.2)).collect();
            if group.is_empty() {
                continue;
            }
            match op {
                -1 | 7 => v = group.last().unwrap().1,
                2 => v += group.iter().map(|g| g.1).sum::<f64>(),
                3 => v -= group.iter().map(|g| g.1).sum::<f64>(),
                _ => {
                    let factor = |x: f64| match op {
                        0 | 4 => x,
                        1 | 5 => {
                            if x == 0.0 {
                                1.0
                            } else {
                                1.0 / x
                            }
                        }
                        _ => 1.0 + x / 100.0,
                    };
                    let mut penalised: Vec<f64> = Vec::new();
                    for (kind, x) in group {
                        let f = factor(x);
                        if !stackable && !matches!(kind, Kind::Ship | Kind::Skill | Kind::Char | Kind::Implant) {
                            penalised.push(f);
                        } else {
                            v *= f;
                        }
                    }
                    for up in [true, false] {
                        let mut side: Vec<f64> = penalised.iter().copied().filter(|f| (*f > 1.0) == up).collect();
                        side.sort_by(|a, b| (b - 1.0).abs().total_cmp(&(a - 1.0).abs()));
                        for (i, f) in side.iter().enumerate() {
                            v *= 1.0 + (f - 1.0) * (-((i as f64) / 2.67).powi(2)).exp();
                        }
                    }
                }
            }
        }
        self.busy.borrow_mut().remove(&(item, attr));
        self.cache.borrow_mut().insert((item, attr), v);
        v
    }

    /// An attribute by name (0 if the game data has no such attribute).
    pub fn get(&self, item: usize, name: &str) -> f64 {
        self.data.attr(name).map_or(0.0, |a| self.value(item, a))
    }

    pub fn charge(&self, module: usize) -> Option<usize> {
        self.items[module].other
    }

    /// Which fitted modules actually run: only `maxGroupActive` of each group (bursts, gas scoops…).
    /// Modules switched off don't run. In fit order, the first ones win.
    pub fn running(&self, fit: &Fit) -> Vec<bool> {
        let mut used: HashMap<u32, f64> = HashMap::new();
        let max_active = self.data.attr("maxGroupActive");
        self.modules
            .iter()
            .zip(&fit.modules)
            .map(|(&i, m)| {
                if !m.active {
                    return false;
                }
                let Some(ma) = max_active.filter(|a| self.items[i].base.contains_key(a)) else { return true };
                let limit = self.value(i, ma);
                let n = used.entry(self.items[i].group).or_default();
                *n += 1.0;
                *n <= limit
            })
            .collect()
    }

    /// The burst effects this fit puts out (running burst modules with a charge loaded).
    pub fn buffs_out(&self, fit: &Fit) -> Vec<Buff> {
        let ids: Vec<Option<u32>> = BUFF_IDS.iter().map(|n| self.data.attr(n)).collect();
        let vals: Vec<Option<u32>> = BUFF_VALUES.iter().map(|n| self.data.attr(n)).collect();
        let running = self.running(fit);
        let mut out = Vec::new();
        for (k, &i) in self.modules.iter().enumerate() {
            if !running[k] || self.charge(i).is_none() {
                continue;
            }
            for (ida, va) in ids.iter().zip(&vals) {
                let (Some(ida), Some(va)) = (ida, va) else { continue };
                let id = self.value(i, *ida) as u32;
                if id > 0 && self.data.buffs.contains_key(&id) {
                    out.push(Buff { id, value: self.value(i, *va) });
                }
            }
        }
        out
    }
}

/// The strongest of each burst effect across a fleet (the game's "aggregate mode").
pub fn strongest(data: &DogmaData, all: impl IntoIterator<Item = Buff>) -> Vec<Buff> {
    let mut best: HashMap<u32, f64> = HashMap::new();
    for b in all {
        let Some(info) = data.buffs.get(&b.id) else { continue };
        best.entry(b.id)
            .and_modify(|v| {
                *v = match info.aggregate {
                    Aggregate::Maximum => v.max(b.value),
                    Aggregate::Minimum => v.min(b.value),
                }
            })
            .or_insert(b.value);
    }
    let mut out: Vec<Buff> = best.into_iter().map(|(id, value)| Buff { id, value }).collect();
    out.sort_by_key(|b| b.id);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The game data a fixture was cut from (CCP's build), and the item types in it.
    fn data() -> DogmaData {
        serde_json::from_str(include_str!("../tests/dogma_fixture.json")).expect("fixture")
    }

    fn id(d: &DogmaData, name: &str) -> u32 {
        d.type_by_name(name).unwrap_or_else(|| panic!("{name} not in the fixture"))
    }

    fn pilot(d: &DogmaData, changes: &[(&str, u8)]) -> Pilot {
        let mut p = d.pilot_all(5);
        for (n, l) in changes {
            p.skills.insert(id(d, n), *l);
        }
        p
    }

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    fn ideal_hulk(d: &DogmaData) -> Fit {
        let m = |n: &str| Module::new(id(d, n));
        Fit {
            ship: id(d, "Hulk"),
            modules: vec![
                m("Mining Laser Upgrade II"),
                m("Mining Laser Upgrade II"),
                m("Mining Laser Upgrade II"),
                m("Multispectrum Shield Hardener II"),
                m("Multispectrum Shield Hardener II"),
                m("Large F-S9 Regolith Compact Shield Extender"),
                m("Mining Survey Chipset II"),
                m("Modulated Strip Miner II"),
                m("Modulated Strip Miner II"),
                m("Medium Processor Overclocking Unit I"),
                m("Medium EM Shield Reinforcer II"),
            ],
            drones: vec![],
            implants: vec![],
        }
    }

    fn porpoise(d: &DogmaData, core: bool) -> Fit {
        let m = |n: &str| Module::new(id(d, n));
        let mut core_m = m("Medium Industrial Core II");
        core_m.active = core;
        Fit {
            ship: id(d, "Porpoise"),
            modules: vec![
                m("Co-Processor II"),
                m("Damage Control II"),
                m("Large Shield Extender II"),
                m("Large Shield Extender II"),
                m("Multispectrum Shield Hardener II"),
                m("Multispectrum Shield Hardener II"),
                Module::with_charge(id(d, "Mining Foreman Burst II"), id(d, "Mining Laser Field Enhancement Charge")),
                Module::with_charge(id(d, "Mining Foreman Burst II"), id(d, "Mining Laser Optimization Charge")),
                m("Medium Asteroid Ore Compressor I"),
                core_m,
                m("Medium Command Processor I"),
                m("Medium Drone Mining Augmentor I"),
                m("Medium Drone Mining Augmentor II"),
            ],
            drones: vec![id(d, "Mining Drone II")],
            implants: vec![],
        }
    }

    fn strip_miner(c: &Calc, d: &DogmaData) -> usize {
        let sm = id(d, "Modulated Strip Miner II");
        *c.modules.iter().find(|&&i| c.items[i].type_id == sm).unwrap()
    }

    /// Validation 1: Unan's Ideal Hulk, his skills (Mining Precision IV, Mining Exploitation IV).
    #[test]
    fn ideal_hulk_matches_the_game() {
        let d = data();
        let p = pilot(&d, &[("Mining Precision", 4), ("Mining Exploitation", 4)]);
        let c = Calc::new(&d, &ideal_hulk(&d), &p, &[]);
        let m = strip_miner(&c, &d);
        assert!(close(c.get(m, "duration") / 1000.0, 32.5, 0.05), "{}", c.get(m, "duration"));
        assert!(close(c.get(m, "miningAmount"), 363.01, 0.01), "{}", c.get(m, "miningAmount"));
        assert!(close(c.get(m, "maxRange") / 1000.0, 19.50, 0.005));
        assert!(close(c.get(m, "miningCritChance") * 100.0, 1.68, 0.001));
        assert!(close(c.get(m, "miningCritBonusYield") * 100.0, 288.0, 0.01));
        assert!(close(c.get(m, "miningWasteProbability"), 27.2, 0.01));
        assert!(close(c.get(m, "miningWastedVolumeMultiplier"), 1.0, 1e-9));
    }

    /// Validation 2: Unan's Porpoise boosts (core off; Mining Director V, Industrial Command Ships IV).
    #[test]
    fn porpoise_bursts_match_the_game() {
        let d = data();
        let booster = pilot(&d, &[("Industrial Command Ships", 4), ("Drone Interfacing", 4), ("Mining Drone Specialization", 3)]);
        let fit = porpoise(&d, false);
        let c = Calc::new(&d, &fit, &booster, &[]);
        // the hull + the Command Processor rig: 3 bursts may run, both fitted ones do
        assert_eq!(c.running(&fit).iter().filter(|r| **r).count(), fit.modules.len() - 1, "only the switched-off core stops");
        let buffs = strongest(&d, c.buffs_out(&fit));
        let range = buffs.iter().find(|b| d.buffs[&b.id].name.contains("Field Enhancement")).unwrap();
        let cycle = buffs.iter().find(|b| d.buffs[&b.id].name.contains("Optimization")).unwrap();
        assert!(close(range.value, 81.0, 1e-6), "{}", range.value);
        assert!(close(cycle.value, -30.375, 1e-6), "{}", cycle.value);
        // on the Meteor Gnasher: 19.50 km → 35.30 km
        let p = pilot(&d, &[("Exhumers", 4), ("Mining Precision", 1), ("Mining Exploitation", 0)]);
        let hulk = meteor_gnasher(&d);
        let b = Calc::new(&d, &hulk, &p, &buffs);
        let m = strip_miner(&b, &d);
        assert!(close(b.get(m, "maxRange") / 1000.0, 35.30, 0.005), "{}", b.get(m, "maxRange"));
        assert!(close(b.get(m, "duration") / 1000.0, 23.4, 0.05), "{}", b.get(m, "duration"));
    }

    fn meteor_gnasher(d: &DogmaData) -> Fit {
        let m = |n: &str| Module::new(id(d, n));
        let crystal = id(d, "Coherent Asteroid Mining Crystal Type A I");
        Fit {
            ship: id(d, "Hulk"),
            modules: vec![
                m("Mining Laser Upgrade II"),
                m("Mining Laser Upgrade II"),
                m("Mining Laser Upgrade II"),
                m("Mining Survey Chipset II"),
                m("Compact Multispectrum Shield Hardener"),
                m("Compact Multispectrum Shield Hardener"),
                m("Medium Shield Extender II"),
                Module::with_charge(id(d, "Modulated Strip Miner II"), crystal),
                Module::with_charge(id(d, "Modulated Strip Miner II"), crystal),
            ],
            drones: vec![],
            implants: vec![],
        }
    }

    /// Validation 3: a crystal, and a second pilot (Exhumers IV, Mining Precision I, no Mining Exploitation).
    #[test]
    fn crystal_matches_the_game() {
        let d = data();
        let p = pilot(&d, &[("Exhumers", 4), ("Mining Precision", 1), ("Mining Exploitation", 0)]);
        let c = Calc::new(&d, &meteor_gnasher(&d), &p, &[]);
        let m = strip_miner(&c, &d);
        assert!(close(c.get(m, "duration") / 1000.0, 33.7, 0.05));
        assert!(close(c.get(m, "miningAmount"), 519.39, 0.01), "{}", c.get(m, "miningAmount"));
        assert!(close(c.get(m, "capacitorNeed"), 24.75, 0.01), "{}", c.get(m, "capacitorNeed"));
        assert!(close(c.get(m, "miningCritChance") * 100.0, 1.32, 0.001));
        assert!(close(c.get(m, "miningCritBonusYield") * 100.0, 240.0, 0.01));
        assert!(close(c.get(m, "miningWasteProbability"), 27.2, 0.01));
        // the crystal only works on its own ores
        let list = c.get(c.charge(m).unwrap(), "specializationAsteroidTypeList") as u32;
        let ores = &d.type_lists[&list].types;
        assert!(ores.contains(&id(&d, "Kernite")) && !ores.contains(&id(&d, "Veldspar")));
    }

    /// Validations 4 + 5: mining drones from the Porpoise, core off and on.
    #[test]
    fn drones_match_the_game() {
        let d = data();
        let p = pilot(&d, &[("Industrial Command Ships", 4), ("Drone Interfacing", 4), ("Mining Drone Specialization", 3)]);
        for (core, amount) in [(false, 108.41), (true, 162.62)] {
            let c = Calc::new(&d, &porpoise(&d, core), &p, &[]);
            let dr = c.drones[0];
            assert!(close(c.get(dr, "miningAmount"), amount, 0.01), "core {core}: {}", c.get(dr, "miningAmount"));
            assert!(close(c.get(dr, "duration") / 1000.0, 60.0, 1e-6));
            assert!(close(c.get(dr, "miningWasteProbability"), 34.0, 1e-6));
        }
    }

    /// Validation 6: a gas scoop on a Pioneer (Mining Destroyer II, Gas Cloud Harvesting I).
    #[test]
    fn gas_matches_the_game() {
        let d = data();
        let p = pilot(&d, &[("Mining Destroyer", 2), ("Gas Cloud Harvesting", 1)]);
        let m = |n: &str| Module::new(id(&d, n));
        let fit = Fit {
            ship: id(&d, "Pioneer"),
            modules: vec![
                m("Inertial Stabilizers II"),
                m("'Halcyon' Core Equalizer I"),
                m("Medium F-S9 Regolith Compact Shield Extender"),
                m("Mining Survey Chipset II"),
                m("1MN Y-S8 Compact Afterburner"),
                m("Gas Cloud Scoop I"),
                m("Gas Cloud Scoop I"),
                m("Gas Cloud Scoop I"),
                m("Salvager I"),
                m("Small Core Defense Field Extender I"),
                m("Small EM Shield Reinforcer I"),
            ],
            drones: vec![],
            implants: vec![],
        };
        let c = Calc::new(&d, &fit, &p, &[]);
        let scoop = id(&d, "Gas Cloud Scoop I");
        let scoops: Vec<usize> = (0..fit.modules.len()).filter(|&k| fit.modules[k].type_id == scoop).collect();
        let s = c.modules[scoops[0]];
        // the game shows 20.3 s: 30 s × 0.75 (role) × 0.90 (Mining Destroyer II) = 20.25 s, rounded up for display
        assert!(close(c.get(s, "duration") / 1000.0, 20.25, 1e-9), "{}", c.get(s, "duration"));
        assert!(close(c.get(s, "miningAmount"), 10.0, 1e-9));
        assert_eq!(c.get(s, "miningWasteProbability"), 0.0);
        // Gas Cloud Harvesting I: one scoop runs
        let running = c.running(&fit);
        assert_eq!(scoops.iter().filter(|&&k| running[k]).count(), 1);
    }

    /// Validation 7: ice. Unan's Retriever "Frost Fiend II", docked, same pilot as the Meteor Gnasher
    /// (Ice Harvesting V, Mining Barge V, Mining Precision I, no Mining Exploitation).
    #[test]
    fn ice_matches_the_game() {
        let d = data();
        let p = pilot(&d, &[("Exhumers", 4), ("Mining Precision", 1), ("Mining Exploitation", 0)]);
        let m = |n: &str| Module::new(id(&d, n));
        let fit = Fit {
            ship: id(&d, "Retriever"),
            modules: vec![
                m("Ice Harvester Upgrade II"),
                m("Ice Harvester Upgrade II"),
                m("Ice Harvester Upgrade II"),
                m("Mining Survey Chipset II"),
                m("10MN Y-S8 Compact Afterburner"),
                m("Ice Harvester II"),
                m("Ice Harvester II"),
            ],
            drones: vec![],
            implants: vec![],
        };
        let c = Calc::new(&d, &fit, &p, &[]);
        let ih = id(&d, "Ice Harvester II");
        let h = *c.modules.iter().find(|&&i| c.items[i].type_id == ih).unwrap();
        // the game shows 1m 29s
        assert!(close(c.get(h, "duration") / 1000.0, 89.0, 0.5), "{}", c.get(h, "duration"));
        assert!(close(c.get(h, "miningAmount"), 1000.0, 1e-9));
        assert!(close(c.get(h, "capacitorNeed"), 12.0, 1e-9));
        assert!(close(c.get(h, "maxRange") / 1000.0, 10.0, 1e-9));
        assert!(close(c.get(h, "miningCritChance") * 100.0, 1.32, 0.001));
        assert!(close(c.get(h, "miningCritBonusYield") * 100.0, 240.0, 0.01));
        assert!(close(c.get(h, "miningWasteProbability"), 27.2, 0.01));
        assert!(c.running(&fit).iter().all(|r| *r), "both harvesters run");
    }

    /// Validation 8: a hauler's holds. Unan's Occator "Dark Star" (Gallente Hauler V, Transport Ships IV). The base
    /// cargo hold is on the type, not in its dogma, so this also checks the builder hands it over.
    #[test]
    fn hauler_holds_match_the_game() {
        let d = data();
        let p = pilot(&d, &[("Transport Ships", 4)]);
        let m = |n: &str| Module::new(id(&d, n));
        let mut modules = vec![m("Expanded Cargohold II"); 6];
        for n in [
            "Medium Micro Jump Drive",
            "10MN Y-S8 Compact Afterburner",
            "50MN Y-T8 Compact Microwarpdrive",
            "Improved Cloaking Device II",
            "Interdiction Nullifier II",
            "Medium Hyperspatial Velocity Optimizer II",
            "Medium Hyperspatial Velocity Optimizer II",
        ] {
            modules.push(m(n));
        }
        let fit = Fit { ship: id(&d, "Occator"), modules, drones: vec![], implants: vec![] };
        let c = Calc::new(&d, &fit, &p, &[]);
        assert!(close(c.get(c.ship, "capacity"), 16754.3, 0.05), "{}", c.get(c.ship, "capacity"));
        assert!(close(c.get(c.ship, "fleetHangarCapacity"), 60000.0, 1e-6), "{}", c.get(c.ship, "fleetHangarCapacity"));
    }

    #[test]
    fn compression_ratios_come_from_the_data() {
        let d = data();
        assert!(close(d.compression_ratio(id(&d, "Blue Ice")).unwrap(), 0.1, 1e-9));
        assert!(close(d.compression_ratio(id(&d, "Veldspar")).unwrap(), 0.01, 1e-9));
    }

    /// Cuts `tests/dogma_fixture.json` from a real SDE zip: `TW_SDE_ZIP=… cargo test -p tetherworks-core make_dogma_fixture -- --ignored`.
    #[test]
    #[ignore]
    fn make_dogma_fixture() {
        let zip = std::env::var("TW_SDE_ZIP").expect("TW_SDE_ZIP");
        let p: crate::gamedata::Progress = Default::default();
        let full = crate::gamedata::build_dataset(Path::new(&zip), &p).expect("build").dogma;
        let names = [
            "Hulk",
            "Porpoise",
            "Pioneer",
            "Mining Laser Upgrade II",
            "Multispectrum Shield Hardener II",
            "Large F-S9 Regolith Compact Shield Extender",
            "Mining Survey Chipset II",
            "Modulated Strip Miner II",
            "Medium Processor Overclocking Unit I",
            "Medium EM Shield Reinforcer II",
            "Compact Multispectrum Shield Hardener",
            "Medium Shield Extender II",
            "Coherent Asteroid Mining Crystal Type A I",
            "Co-Processor II",
            "Damage Control II",
            "Large Shield Extender II",
            "Mining Foreman Burst II",
            "Mining Laser Field Enhancement Charge",
            "Mining Laser Optimization Charge",
            "Medium Asteroid Ore Compressor I",
            "Medium Industrial Core II",
            "Medium Command Processor I",
            "Medium Drone Mining Augmentor I",
            "Medium Drone Mining Augmentor II",
            "Mining Drone II",
            "Inertial Stabilizers II",
            "'Halcyon' Core Equalizer I",
            "Medium F-S9 Regolith Compact Shield Extender",
            "1MN Y-S8 Compact Afterburner",
            "Gas Cloud Scoop I",
            "Salvager I",
            "Small Core Defense Field Extender I",
            "Small EM Shield Reinforcer I",
            "Kernite",
            "Veldspar",
            "Blue Ice",
            "Retriever",
            "Ice Harvester Upgrade II",
            "Ice Harvester II",
            "10MN Y-S8 Compact Afterburner",
            "Occator",
            "Expanded Cargohold II",
            "Medium Micro Jump Drive",
            "50MN Y-T8 Compact Microwarpdrive",
            "Improved Cloaking Device II",
            "Interdiction Nullifier II",
            "Medium Hyperspatial Velocity Optimizer II",
            "Hobgoblin I",
            "Hobgoblin II",
            "Mining Drone I",
            "Acolyte I",
            "Simple Asteroid Mining Crystal Type A I",
            "Complex Asteroid Mining Crystal Type A I",
            "Miasmos",
            "Orca",
            "Celadon Mykoserocin",
            "Coherent Asteroid Mining Crystal Type A II",
            "Coherent Asteroid Mining Crystal Type B II",
            "Mining Equipment Preservation Charge",
            "Mining Laser Efficiency Charge",
            "Jaspet",
            "Jaspet II-Grade",
            "Omber",
            "Omber II-Grade",
        ];
        let mut keep: HashSet<u32> = names.iter().map(|n| full.type_by_name(n).unwrap_or_else(|| panic!("{n}"))).collect();
        keep.extend(full.skills());
        for raw in ["Veldspar", "Blue Ice", "Celadon Mykoserocin", "Jaspet", "Jaspet II-Grade", "Omber", "Omber II-Grade"].map(|n| full.type_by_name(n).unwrap()) {
            keep.insert(full.compressed[&raw]);
        }
        let mut d = DogmaData { attrs: full.attrs.clone(), buffs: full.buffs.clone(), categories: full.categories.clone(), groups: full.groups.clone(), ..Default::default() };
        for id in &keep {
            let t = full.types[id].clone();
            for e in &t.effects {
                d.effects.insert(*e, full.effects[e].clone());
            }
            d.types.insert(*id, t);
        }
        for (raw, c) in &full.compressed {
            if keep.contains(raw) {
                d.compressed.insert(*raw, *c);
                d.volumes.insert(*raw, full.volumes[raw]);
                d.volumes.insert(*c, full.volumes[c]);
            }
        }
        let list_attrs = [full.attr("specializationAsteroidTypeList").unwrap(), full.attr("compressibleItemsTypeList").unwrap()];
        for t in d.types.values() {
            for (a, v) in &t.attrs {
                if list_attrs.contains(a) {
                    let mut l = full.type_lists[&(*v as u32)].clone();
                    l.types.retain(|x| keep.contains(x));
                    d.type_lists.insert(*v as u32, l);
                }
            }
        }
        let json = serde_json::to_string(&d).unwrap();
        std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/dogma_fixture.json"), json).unwrap();
        println!("full: {} types, {} effects, {} bytes", full.types.len(), full.effects.len(), serde_json::to_string(&full).unwrap().len());
    }

    #[test]
    fn keeps_old_data_when_the_new_looks_broken() {
        let d = data();
        assert!(check_new(&DogmaData::default(), &d).is_err());
        assert!(check_new(&d, &d).is_ok());
    }
}
