//! Saved fleets and what they mine: each ship's fit made ready for the target (crystals, burst charges,
//! industrial core), boosts across the fleet, output, crits, residue, hauler fill times and compression.


use serde::{Deserialize, Serialize};
use tetherworks_core::dogma::{Buff, Calc, DogmaData, Fit, Pilot, strongest};

use crate::fits::{self, Counts, Role, SavedFit};

pub const FLEETS_FILE: &str = "fleet_fleets.json";

/// At most this many drones fly at once.
const DRONES_OUT: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PilotRef {
    /// One of your characters, with their synced skills.
    Character(u64),
    /// A made-up pilot with every skill at V (fleets saved before hypothetical pilots; moved onto
    /// the "All V pilot" when they load).
    AllV,
    /// A saved hypothetical pilot (`pilots::Hypo`).
    Hypo(u64),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ship {
    pub id: u64,
    pub pilot: PilotRef,
    #[serde(default)]
    pub fit: Option<u64>,
    /// Grid cell on the board.
    pub c: i32,
    pub r: i32,
    /// Industrial core on/off; None = on if fitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core: Option<bool>,
    /// Hauler holds counted, by label; None = the default (fleet hangar or ore hold).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holds: Option<Vec<String>>,
    /// Burst modules switched off (by index in the fit).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bursts_off: Vec<usize>,
    /// Working values typed over: (chip key, value).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<(String, f64)>,
    /// Crystal tech and type this pilot runs (per ship: skills differ).
    #[serde(default)]
    pub crystal: fits::Crystal,
    /// Burst charges chosen on the card: (module index, charge); others keep the fit's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub charges: Vec<(usize, u32)>,
}

impl Ship {
    pub fn new(id: u64, pilot: PilotRef, c: i32, r: i32) -> Self {
        Ship { id, pilot, fit: None, c, r, core: None, holds: None, bursts_off: vec![], overrides: vec![], crystal: fits::Crystal::default(), charges: vec![] }
    }

    fn overridden(&self, key: &str) -> Option<f64> {
        self.overrides.iter().find(|(k, _)| k == key).map(|(_, v)| *v)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fleet {
    pub id: u64,
    pub name: String,
    /// What the fleet is mining (a raw ore, ice or gas type).
    #[serde(default)]
    pub target: Option<u32>,
    #[serde(default)]
    pub ships: Vec<Ship>,
    /// Use a compressor in the fleet for hauler fill times.
    #[serde(default = "yes")]
    pub compress: bool,
}

fn yes() -> bool {
    true
}

impl Fleet {
    pub fn new(id: u64, name: String) -> Self {
        Fleet { id, name, target: None, ships: vec![], compress: true }
    }

    /// The nearest free cell to (c, r), searching outwards ring by ring. `skip` = a ship being moved.
    pub fn free_cell(&self, c: i32, r: i32, skip: Option<u64>) -> (i32, i32) {
        let taken = |cc: i32, rr: i32| self.ships.iter().any(|s| Some(s.id) != skip && s.c == cc && s.r == rr);
        if !taken(c, r) {
            return (c, r);
        }
        for d in 1..200 {
            for rr in r - d..=r + d {
                for cc in c - d..=c + d {
                    if (rr - r).abs().max((cc - c).abs()) == d && !taken(cc, rr) {
                        return (cc, rr);
                    }
                }
            }
        }
        (c, r)
    }
}

/// What can be mined, and what a mining module or drone mines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ore,
    Ice,
    Gas,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Ore => "ore",
            Kind::Ice => "ice",
            Kind::Gas => "gas",
        }
    }
}

pub fn target_kind(d: &DogmaData, target: u32) -> Kind {
    let group = d.group_name(target);
    if group == "Ice" {
        Kind::Ice
    } else if group.contains("Cloud") || d.category_name(target) == "Celestial" {
        Kind::Gas
    } else {
        Kind::Ore
    }
}

/// From the skills it needs: Ice Harvesting (or ice drone skills) → ice, Gas Cloud Harvesting → gas, else ore.
pub fn tool_kind(d: &DogmaData, type_id: u32) -> Kind {
    let skills: Vec<String> = (1..=6).filter_map(|n| d.base(type_id, &format!("requiredSkill{n}"))).map(|s| d.name(s as u32)).collect();
    if skills.iter().any(|s| s.contains("Ice Harvesting")) {
        Kind::Ice
    } else if skills.iter().any(|s| s.contains("Gas Cloud")) {
        Kind::Gas
    } else {
        Kind::Ore
    }
}

/// Everything that can be a fleet's target (raw types that compress), sorted by group then name.
pub fn targets(d: &DogmaData) -> Vec<u32> {
    let mut v: Vec<u32> = d.compressed.keys().copied().filter(|t| d.types.contains_key(t)).collect();
    v.sort_by_cached_key(|&t| (kind_order(target_kind(d, t)), d.group_name(t).to_string(), d.name(t)));
    v
}

fn kind_order(k: Kind) -> u8 {
    match k {
        Kind::Ore => 0,
        Kind::Ice => 1,
        Kind::Gas => 2,
    }
}

fn is_core(d: &DogmaData, type_id: u32) -> bool {
    d.name(type_id).contains("Industrial Core")
}

/// The fit as it flies in this fleet: core on/off, bursts chosen with the ship's charges, and the
/// ship's crystal choice made for the target. Charges are assumed to be stocked.
pub fn prepared(d: &DogmaData, saved: &SavedFit, ship: &Ship, target: Option<u32>) -> Fit {
    let mut fit = saved.fit.clone();
    // fits saved before charges were chosen: give bursts their charges now
    fits::settle(d, &mut fit);
    for (i, m) in fit.modules.iter_mut().enumerate() {
        if is_core(d, m.type_id) {
            m.active = ship.core.unwrap_or(true);
        }
        if fits::is_mining_burst(d, m.type_id) {
            m.active = m.active && !ship.bursts_off.contains(&i);
            if let Some((_, c)) = ship.charges.iter().find(|(k, _)| *k == i) {
                m.charge = Some(*c);
            }
        } else if fits::takes_crystals(d, m.type_id) {
            // only a crystal made for the target counts (the game won't mine with the wrong one)
            m.charge = target.and_then(|t| fits::crystal_for(d, m.type_id, t, ship.crystal));
        }
    }
    fit
}

/// One running mining module or drone, worked out.
#[derive(Clone, Debug, PartialEq)]
pub struct Rate {
    pub type_id: u32,
    pub charge: Option<u32>,
    pub drone: bool,
    /// m³ per cycle.
    pub amount: f64,
    /// Seconds.
    pub cycle: f64,
    pub crit_chance: f64,
    pub crit_bonus: f64,
    /// Residue chance per cycle (0–1) and how much of a cycle's amount it takes.
    pub residue_chance: f64,
    pub residue_mult: f64,
}

impl Rate {
    /// m³ per hour taken from the rock (no crit bonus: that ore doesn't come from the rock).
    pub fn mined_per_hour(&self) -> f64 {
        if self.cycle <= 0.0 { 0.0 } else { self.amount * 3600.0 / self.cycle }
    }

    /// m³ per hour lost from the rock to residue.
    pub fn wasted_per_hour(&self) -> f64 {
        self.mined_per_hour() * self.residue_chance * self.residue_mult
    }

    /// m³ per hour, with the expected crit bonus.
    pub fn per_hour(&self) -> f64 {
        if self.cycle <= 0.0 {
            return 0.0;
        }
        self.amount * (1.0 + self.crit_chance * self.crit_bonus) * 3600.0 / self.cycle
    }
}

/// One factor in a figure's working: shown as a chip.
#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    pub key: String,
    pub label: &'static str,
    pub source: String,
    /// The base value for the first chip, a multiplier for the rest.
    pub value: f64,
    pub overridden: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShipResult {
    pub role: Option<Role>,
    pub fit: Option<Fit>,
    pub rates: Vec<Rate>,
    /// m³ per hour, overrides applied.
    pub m3h: f64,
    /// Why this ship mines nothing although it could ("Can't mine Blue Ice").
    pub cant: Option<String>,
    /// Bursts fitted: (module index, running).
    pub bursts: Vec<(usize, bool)>,
    pub has_core: bool,
    /// Hauler holds: (label, m³, counted).
    pub holds: Vec<(&'static str, f64, bool)>,
    /// Hours to fill: (with compression if on, without).
    pub fill: Option<(f64, f64)>,
    /// A booster's fleet hangar and ore hold (with its pilot): where most fleets keep their ore.
    pub storage: Vec<(&'static str, f64)>,
    pub amount_chips: Vec<Chip>,
    pub cycle_chips: Vec<Chip>,
    /// Skills not synced for this character: worked out with none.
    pub no_skills: bool,
    /// Skills the pilot lacks for the hull, modules, rigs, charges or drones (real characters only).
    /// The ship still counts in every figure, as if trained.
    pub missing: Vec<Missing>,
}

/// One skill a pilot lacks, and the items that need it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Missing {
    pub skill: u32,
    /// The highest level any of the items needs.
    pub need: u8,
    pub has: u8,
    /// Type IDs, in fit order, each once.
    pub items: Vec<u32>,
}

/// How many different items a pilot can't fly or use.
pub fn unusable(missing: &[Missing]) -> usize {
    let mut v: Vec<u32> = missing.iter().flat_map(|m| m.items.iter().copied()).collect();
    v.sort_unstable();
    v.dedup();
    v.len()
}

/// Adds `more` to `into`: new skills appended, the higher level needed kept, items joined.
pub fn merge_missing(into: &mut Vec<Missing>, more: &[Missing]) {
    for m in more {
        match into.iter_mut().find(|x| x.skill == m.skill) {
            Some(x) => {
                x.need = x.need.max(m.need);
                for t in &m.items {
                    if !x.items.contains(t) {
                        x.items.push(*t);
                    }
                }
            }
            None => into.push(m.clone()),
        }
    }
}

/// The skills a pilot lacks for a fit: the hull, then modules and rigs with their charges, then drones.
pub fn missing_skills(d: &DogmaData, fit: &Fit, pilot: &Pilot) -> Vec<Missing> {
    let mut items: Vec<u32> = vec![fit.ship];
    for m in &fit.modules {
        items.push(m.type_id);
        items.extend(m.charge);
    }
    items.extend(&fit.drones);
    items.extend(&fit.implants);
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<Missing> = Vec::new();
    for t in items {
        if !seen.insert(t) {
            continue;
        }
        for (skill, need, has) in d.missing_skills(t, pilot) {
            match out.iter_mut().find(|m| m.skill == skill) {
                Some(m) => {
                    m.need = m.need.max(need);
                    m.items.push(t);
                }
                None => out.push(Missing { skill, need, has, items: vec![t] }),
            }
        }
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FleetResult {
    pub ships: Vec<ShipResult>,
    pub m3h: f64,
    /// Units per hour of the target (None without a target).
    pub units_h: Option<f64>,
    /// Averages over the fleet's mining, weighted by m³.
    pub crit_chance: f64,
    pub crit_bonus: f64,
    pub residue_chance: f64,
    /// Share of the mined volume lost to residue.
    pub residue_lost: f64,
    /// The strongest of each burst reaching the fleet: (name, value).
    pub buffs: Vec<(String, f64)>,
    /// Ships whose bursts count (indices into the fleet's ships).
    pub boosters: Vec<usize>,
    /// Compressing for haulers: (ratio, ship index, compressor type).
    pub compress: Option<(f64, usize, u32)>,
    /// A compressor that could be used (on or off).
    pub can_compress: bool,
}

/// Works out a whole fleet. `pilot` gives each ship's pilot (None = skills not synced). The working
/// (chips) is worked out for the `detail` ship and for ships with values typed over.
pub fn work(d: &DogmaData, fleet: &Fleet, library: &[SavedFit], pilot: &dyn Fn(PilotRef) -> Option<Pilot>, detail: Option<u64>) -> FleetResult {
    let mut out = FleetResult::default();
    let empty = Pilot::default();
    let pilots: Vec<(Pilot, bool)> = fleet
        .ships
        .iter()
        .map(|s| match pilot(s.pilot) {
            Some(p) => (p, false),
            None => (empty.clone(), true),
        })
        .collect();
    let saved: Vec<Option<&SavedFit>> = fleet.ships.iter().map(|s| s.fit.and_then(|f| library.iter().find(|x| x.id == f))).collect();
    let mut fitted: Vec<Option<Fit>> = fleet.ships.iter().zip(&saved).map(|(s, f)| f.map(|f| prepared(d, f, s, fleet.target))).collect();
    // implants come from the pilot, never from the fit's text
    for (f, (p, _)) in fitted.iter_mut().zip(&pilots) {
        if let Some(f) = f {
            f.implants = p.implants.clone();
        }
    }
    let roles: Vec<Option<Role>> = saved.iter().map(|f| f.map(|f| f.role(d))).collect();

    // boosts: the strongest of each burst from every booster
    let mut all = Vec::new();
    for (i, f) in fitted.iter().enumerate() {
        if roles[i] != Some(Role::Booster) {
            continue;
        }
        let Some(f) = f else { continue };
        let c = Calc::new(d, f, &pilots[i].0, &[]);
        let b = c.buffs_out(f);
        if !b.is_empty() {
            out.boosters.push(i);
        }
        all.extend(b);
    }
    let buffs: Vec<Buff> = strongest(d, all);
    let mut names: Vec<(String, f64)> = buffs.iter().filter_map(|b| d.buffs.get(&b.id).map(|i| (buff_label(&i.name), b.value))).collect();
    names.sort_by(|a, b| a.0.cmp(&b.0));
    out.buffs = names;

    let kind = fleet.target.map(|t| target_kind(d, t));
    for (i, ship) in fleet.ships.iter().enumerate() {
        let mut r = ShipResult { role: roles[i], fit: fitted[i].clone(), no_skills: pilots[i].1, ..Default::default() };
        let Some(fit) = &fitted[i] else {
            out.ships.push(r);
            continue;
        };
        let p = &pilots[i].0;
        if !pilots[i].1 {
            r.missing = missing_skills(d, fit, p);
        }
        let c = Calc::new(d, fit, p, &buffs);
        let running = c.running(fit);
        r.has_core = fit.modules.iter().any(|m| is_core(d, m.type_id));
        r.bursts = fit.modules.iter().enumerate().filter(|(_, m)| fits::is_mining_burst(d, m.type_id)).map(|(k, _)| (k, running[k])).collect();
        if matches!(roles[i], Some(Role::Miner | Role::Booster)) {
            let mut wrong = None;
            for (k, m) in fit.modules.iter().enumerate() {
                if !running[k] || fits::counts(d, m.type_id) != Some(Counts::Mining) {
                    continue;
                }
                let tk = tool_kind(d, m.type_id);
                if kind.is_some_and(|k| k != tk) {
                    wrong = Some(tk);
                    continue;
                }
                r.rates.push(rate(&c, c.modules[k], m.type_id, m.charge, false));
            }
            let mut flying = 0;
            for (k, &t) in fit.drones.iter().enumerate() {
                if flying >= DRONES_OUT || d.base(t, "miningAmount").is_none_or(|v| v <= 0.0) {
                    continue;
                }
                let tk = tool_kind(d, t);
                if kind.is_some_and(|k| k != tk) {
                    wrong = Some(tk);
                    continue;
                }
                flying += 1;
                r.rates.push(rate(&c, c.drones[k], t, None, true));
            }
            if r.rates.is_empty()
                && let (Some(_), Some(t)) = (wrong, fleet.target)
            {
                r.cant = Some(format!("Can't mine {}", d.name(t)));
            }
            if let Some(first) = r.rates.first().cloned()
                && (detail == Some(ship.id) || !ship.overrides.is_empty())
            {
                let (a, cy) = chips(d, fit, &first, p, &buffs, ship, &out.boosters.iter().map(|&b| booster_name(d, &saved, b)).collect::<Vec<_>>());
                // overrides scale every module the same way
                let scale = |chips: &[Chip], computed: f64| -> f64 {
                    let v: f64 = chips.iter().map(|c| c.value).product();
                    if computed > 0.0 { v / computed } else { 1.0 }
                };
                let sa = scale(&a, first.amount);
                let sc = scale(&cy, first.cycle);
                for x in &mut r.rates {
                    x.amount *= sa;
                    x.cycle *= sc;
                }
                r.amount_chips = a;
                r.cycle_chips = cy;
            }
            r.m3h = r.rates.iter().map(Rate::per_hour).sum();
        }
        if roles[i] == Some(Role::Booster) {
            r.storage = fits::holds_for(d, fit, p).into_iter().filter(|(l, _)| *l != "Cargo hold").collect();
        }
        if roles[i] == Some(Role::Hauler) {
            let h = fits::holds_for(d, fit, p);
            let default_on = |label: &str| {
                let has_drop = h.iter().any(|(l, _)| *l != "Cargo hold");
                let first_drop = h.iter().find(|(l, _)| *l != "Cargo hold").map(|(l, _)| *l);
                if has_drop { Some(label) == first_drop } else { true }
            };
            r.holds = h.iter().map(|(l, v)| (*l, *v, ship.holds.as_ref().map_or_else(|| default_on(l), |on| on.iter().any(|x| x == l)))).collect();
        }
        out.ships.push(r);
    }

    // fleet totals
    out.m3h = out.ships.iter().map(|s| s.m3h).sum();
    let w = |f: &dyn Fn(&Rate) -> f64| -> f64 {
        let (mut num, mut den) = (0.0, 0.0);
        for s in &out.ships {
            for x in &s.rates {
                let v = x.per_hour();
                num += f(x) * v;
                den += v;
            }
        }
        if den > 0.0 { num / den } else { 0.0 }
    };
    out.crit_chance = w(&|x| x.crit_chance);
    out.crit_bonus = w(&|x| x.crit_bonus);
    out.residue_chance = w(&|x| x.residue_chance);
    out.residue_lost = w(&|x| x.residue_chance * x.residue_mult);
    out.units_h = fleet.target.and_then(|t| d.volumes.get(&t)).filter(|v| **v > 0.0).map(|v| out.m3h / v);

    // compression: a compressor for the target, with its industrial core on
    if let Some(t) = fleet.target {
        for (i, f) in fitted.iter().enumerate() {
            let Some(f) = f else { continue };
            let core_on = f.modules.iter().any(|m| is_core(d, m.type_id) && m.active);
            let comp = f
                .modules
                .iter()
                .map(|m| m.type_id)
                .find(|&m| d.base(m, "compressibleItemsTypeList").and_then(|l| d.type_lists.get(&(l as u32))).is_some_and(|l| l.types.contains(&t)));
            if let (Some(m), true) = (comp, core_on)
                && let Some(ratio) = d.compression_ratio(t)
            {
                out.can_compress = true;
                if fleet.compress {
                    out.compress = Some((ratio, i, m));
                }
                break;
            }
        }
    }
    let ratio = out.compress.map_or(1.0, |c| c.0);
    for s in &mut out.ships {
        let m3: f64 = s.holds.iter().filter(|h| h.2).map(|h| h.1).sum();
        if !s.holds.is_empty() && out.m3h > 0.0 && m3 > 0.0 {
            s.fill = Some((m3 / (out.m3h * ratio), m3 / out.m3h));
        }
    }
    out
}

fn booster_name(d: &DogmaData, saved: &[Option<&SavedFit>], i: usize) -> String {
    saved[i].map_or_else(String::new, |f| d.name(f.fit.ship))
}

/// "Mining Burst: Mining Laser Field Enhancement: Mining Range" → "Field Enhancement".
fn buff_label(name: &str) -> String {
    let parts: Vec<&str> = name.split(':').map(str::trim).collect();
    let short = if parts.len() >= 2 { parts[1] } else { name };
    short.trim_start_matches("Mining Laser ").to_string()
}

fn rate(c: &Calc, item: usize, type_id: u32, charge: Option<u32>, drone: bool) -> Rate {
    Rate {
        type_id,
        charge,
        drone,
        amount: c.get(item, "miningAmount"),
        cycle: c.get(item, "duration") / 1000.0,
        crit_chance: c.get(item, "miningCritChance"),
        crit_bonus: c.get(item, "miningCritBonusYield"),
        residue_chance: c.get(item, "miningWasteProbability") / 100.0,
        residue_mult: c.get(item, "miningWastedVolumeMultiplier"),
    }
}

/// The working for a mining module or drone, as chips: base, then what the hull, crystal, skills,
/// the rest of the fit and boosts each multiply it by. Worked out by adding one part at a time.
fn chips(d: &DogmaData, fit: &Fit, x: &Rate, pilot: &Pilot, buffs: &[Buff], ship: &Ship, boosters: &[String]) -> (Vec<Chip>, Vec<Chip>) {
    let none = Pilot::default();
    let alone = |charge: Option<u32>| -> Fit {
        let mut f = Fit { ship: fit.ship, ..Default::default() };
        if x.drone {
            f.drones.push(x.type_id);
        } else {
            f.modules.push(tetherworks_core::dogma::Module { type_id: x.type_id, charge, active: true });
        }
        f
    };
    let get = |f: &Fit, p: &Pilot, b: &[Buff], attr: &str| -> f64 {
        let c = Calc::new(d, f, p, b);
        let item = if x.drone { c.drones[0] } else { c.modules[0] };
        c.get(item, attr)
    };
    // the same module in the full fit: the first of its type
    let full = |attr: &str, b: &[Buff]| -> f64 {
        let c = Calc::new(d, fit, pilot, b);
        let item = if x.drone {
            fit.drones.iter().position(|t| *t == x.type_id).map(|k| c.drones[k])
        } else {
            fit.modules.iter().position(|m| m.type_id == x.type_id).map(|k| c.modules[k])
        };
        item.map_or(0.0, |i| c.get(i, attr))
    };
    let mods: Vec<String> = {
        let mut v: Vec<(u32, usize)> = vec![];
        for m in &fit.modules {
            if m.type_id != x.type_id && fits::counts(d, m.type_id).is_some() && !fits::is_mining_burst(d, m.type_id) {
                match v.iter_mut().find(|(t, _)| *t == m.type_id) {
                    Some(e) => e.1 += 1,
                    None => v.push((m.type_id, 1)),
                }
            }
        }
        v.iter().map(|(t, n)| if *n > 1 { format!("{n} × {}", d.name(*t)) } else { d.name(*t) }).collect()
    };
    let make = |attr: &str, scale: f64, unit: &'static str| -> Vec<Chip> {
        let base = d.base(x.type_id, attr).unwrap_or(0.0) * scale;
        let a = get(&alone(None), &none, &[], attr) * scale;
        let a2 = if x.charge.is_some() { get(&alone(x.charge), &none, &[], attr) * scale } else { a };
        let skills_only = Pilot { implants: vec![], ..pilot.clone() };
        let b = get(&alone(x.charge), &skills_only, &[], attr) * scale;
        let with_implants = Fit { implants: pilot.implants.clone(), ..alone(x.charge) };
        let bi = get(&with_implants, &skills_only, &[], attr) * scale;
        let cf = full(attr, &[]) * scale;
        let dd = full(attr, buffs) * scale;
        let ratio = |n: f64, m: f64| if m.abs() > 1e-12 { n / m } else { 1.0 };
        let what = if x.drone { "drone" } else { "module" };
        let mut v =
            vec![Chip { key: format!("{attr}.base"), label: "Base", source: format!("{} {what} ({unit})", d.name(x.type_id)), value: base, overridden: false }];
        let mut push = |key: &str, label: &'static str, source: String, value: f64| {
            if (value - 1.0).abs() > 1e-9 {
                v.push(Chip { key: format!("{attr}.{key}"), label, source, value, overridden: false });
            }
        };
        push("hull", "Hull", format!("{} role bonus", d.name(fit.ship)), ratio(a, base));
        if let Some(ch) = x.charge {
            push("crystal", "Crystal", d.name(ch), ratio(a2, a));
        }
        push("skills", "Skills", "the pilot's skills, incl. hull bonuses per level".into(), ratio(b, a2));
        let implants: Vec<String> = pilot.implants.iter().map(|t| d.name(*t)).collect();
        push("implants", "Implants", implants.join(", "), ratio(bi, b));
        push("fit", "Fit", if mods.is_empty() { "the rest of the fit".into() } else { mods.join(", ") }, ratio(cf, bi));
        push("boosts", "Boosts", if boosters.is_empty() { "fleet boosts".into() } else { format!("bursts from {}", boosters.join(", ")) }, ratio(dd, cf));
        for c in &mut v {
            if let Some(o) = ship.overridden(&c.key) {
                c.value = o;
                c.overridden = true;
            }
        }
        v
    };
    (make("miningAmount", 1.0, "m³ per cycle"), make("duration", 0.001, "seconds per cycle"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eft::{self, tests::*};

    fn saved(d: &DogmaData, id: u64, text: &str) -> SavedFit {
        let r = eft::read(d, text).unwrap();
        SavedFit { id, name: r.name, fit: r.fit, role: None }
    }

    fn pilot(d: &DogmaData, levels: &[(&str, u8)]) -> Pilot {
        let mut p = d.pilot_all(5);
        for (n, l) in levels {
            p.skills.insert(d.type_by_name(n).unwrap(), *l);
        }
        p
    }

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    /// Meteor Gnasher pilot: all V but Exhumers IV, Mining Precision I, Mining Exploitation 0.
    fn gnasher_pilot(d: &DogmaData) -> Pilot {
        pilot(d, &[("Exhumers", 4), ("Mining Precision", 1), ("Mining Exploitation", 0)])
    }

    fn one(d: &DogmaData, fit: u64, target: &str) -> Fleet {
        let mut f = Fleet::new(1, "Test".into());
        f.target = d.type_by_name(target);
        let mut s = Ship::new(1, PilotRef::AllV, 0, 0);
        s.fit = Some(fit);
        f.ships.push(s);
        f
    }

    #[test]
    fn crystals_follow_the_target() {
        let d = data();
        let lib = vec![saved(&d, 1, METEOR_GNASHER)];
        let p = gnasher_pilot(&d);
        let pf = |_| Some(p.clone());
        // Kernite is an uncommon ore: the Coherent crystal (validation 3: 519.39 m³, 33.7 s)
        let r = work(&d, &one(&d, 1, "Kernite"), &lib, &pf, Some(1));
        let s = &r.ships[0];
        assert_eq!(s.rates.iter().filter(|x| !x.drone).count(), 2);
        assert_eq!(s.rates[0].charge, d.type_by_name("Coherent Asteroid Mining Crystal Type A I"));
        assert!(close(s.rates[0].amount, 519.39, 0.01), "{}", s.rates[0].amount);
        assert!(close(s.rates[0].cycle, 33.66, 0.01), "{}", s.rates[0].cycle);
        // Veldspar is common: the Simple crystal
        let r = work(&d, &one(&d, 1, "Veldspar"), &lib, &pf, Some(1));
        assert_eq!(r.ships[0].rates[0].charge, d.type_by_name("Simple Asteroid Mining Crystal Type A I"));
        // Ice: the strip miners and mining drones can't
        let r = work(&d, &one(&d, 1, "Blue Ice"), &lib, &pf, Some(1));
        assert_eq!(r.ships[0].cant.as_deref(), Some("Can't mine Blue Ice"));
        assert_eq!(r.m3h, 0.0);
    }

    #[test]
    fn the_crystal_choice_counts() {
        let d = data();
        let lib = vec![saved(&d, 1, METEOR_GNASHER)];
        let mut f = one(&d, 1, "Kernite");
        assert_eq!(f.ships[0].crystal, fits::Crystal { tech: 1, kind: 'A' }, "ships start at I / A");
        f.ships[0].crystal = fits::Crystal { tech: 2, kind: 'B' };
        let p = gnasher_pilot(&d);
        let r = work(&d, &f, &lib, &|_| Some(p.clone()), Some(1));
        assert_eq!(r.ships[0].rates[0].charge, d.type_by_name("Coherent Asteroid Mining Crystal Type B II"));
        // Veldspar: only Simple Type A I is in the test data, so the closest made for it
        f.target = d.type_by_name("Veldspar");
        let r = work(&d, &f, &lib, &|_| Some(p.clone()), Some(1));
        assert_eq!(r.ships[0].rates[0].charge, d.type_by_name("Simple Asteroid Mining Crystal Type A I"));
    }

    #[test]
    fn missing_skills_are_listed_but_still_count() {
        let d = data();
        let lib = vec![saved(&d, 1, METEOR_GNASHER)];
        let mut f = one(&d, 1, "Kernite");
        f.ships[0].pilot = PilotRef::Character(7);
        f.ships[0].crystal = fits::Crystal { tech: 2, kind: 'B' };
        let hulk = d.type_by_name("Hulk").unwrap();
        let exhumers = d.type_by_name("Exhumers").unwrap();
        let crystal = d.type_by_name("Coherent Asteroid Mining Crystal Type B II").unwrap();
        let (crystal_skill, _) = d.required_skills(crystal)[0];
        // no Exhumers, and not the Tech II crystal's skill either
        let mut p = pilot(&d, &[("Exhumers", 0)]);
        p.skills.remove(&crystal_skill);
        let r = work(&d, &f, &lib, &|_| Some(p.clone()), None);
        let s = &r.ships[0];
        let ex = s.missing.iter().find(|m| m.skill == exhumers).expect("Exhumers missing");
        assert_eq!((ex.need, ex.has), (1, 0), "old game data has no levels: counts as I");
        assert_eq!(ex.items, vec![hulk]);
        assert!(s.missing.iter().any(|m| m.skill == crystal_skill && m.items.contains(&crystal)), "{:?}", s.missing);
        assert!(unusable(&s.missing) >= 2);
        assert!(s.m3h > 0.0, "the ship still counts");
        // all V pilots and characters without synced skills never warn
        f.ships[0].pilot = PilotRef::AllV;
        let all_v = d.pilot_all(5);
        assert!(work(&d, &f, &lib, &|_| Some(all_v.clone()), None).ships[0].missing.is_empty());
        f.ships[0].pilot = PilotRef::Character(7);
        assert!(work(&d, &f, &lib, &|_| None, None).ships[0].missing.is_empty());
    }

    #[test]
    fn required_levels_come_from_the_game_data() {
        let mut d = data();
        let hulk = d.type_by_name("Hulk").unwrap();
        let exhumers = d.type_by_name("Exhumers").unwrap();
        // game data with the levels kept: Exhumers needed at V, say
        let level1 = 277;
        d.attrs.insert(level1, tetherworks_core::dogma::AttrInfo { name: "requiredSkill1Level".into(), default: 0.0, stackable: true });
        d.types.get_mut(&hulk).unwrap().attrs.push((level1, 5.0));
        assert!(d.required_skills(hulk).contains(&(exhumers, 5)));
        let p = pilot(&d, &[("Exhumers", 4)]);
        assert_eq!(d.missing_skills(hulk, &p), vec![(exhumers, 5, 4)]);
        assert!(d.missing_skills(hulk, &d.pilot_all(5)).is_empty());
    }

    #[test]
    fn implants_come_from_the_pilot() {
        let mut d = data();
        // the test game data has no implants: a made-up one with Astrogeology's mining bonus
        let astro = d.type_by_name("Astrogeology").unwrap();
        let mut imp = d.types[&astro].clone();
        imp.name = "Test Mining Implant".into();
        // an implant's bonus is flat (a skill's grows with its level): keep the ship-modules effect, +5 %
        imp.effects.retain(|e| d.effects.get(e).is_some_and(|x| x.mods.iter().any(|m| m.func == tetherworks_core::dogma::Func::LocationSkill)));
        let bonus = d.attr("miningAmountBonus").unwrap();
        imp.attrs = vec![(bonus, 5.0)];
        d.types.insert(990_001, imp);
        let mut saved_fit = saved(&d, 1, METEOR_GNASHER);
        saved_fit.fit.implants = vec![990_001]; // in the fit's text: never used
        let lib = vec![saved_fit];
        let mut f = one(&d, 1, "Kernite");
        f.ships[0].pilot = PilotRef::Character(7);
        let plain = d.pilot_all(5);
        let mut with = plain.clone();
        with.implants = vec![990_001];
        let a = work(&d, &f, &lib, &|_| Some(plain.clone()), Some(1));
        let b = work(&d, &f, &lib, &|_| Some(with.clone()), Some(1));
        assert!(a.ships[0].fit.as_ref().unwrap().implants.is_empty(), "the fit's own implants aren't used");
        assert!(b.ships[0].m3h > a.ships[0].m3h * 1.01, "{} vs {}", b.ships[0].m3h, a.ships[0].m3h);
        assert!(!a.ships[0].amount_chips.iter().any(|c| c.label == "Implants"));
        let chip = b.ships[0].amount_chips.iter().find(|c| c.label == "Implants").expect("an Implants step");
        assert!(chip.value > 1.01 && chip.source.contains("Test Mining Implant"), "{chip:?}");
        let product: f64 = b.ships[0].amount_chips.iter().map(|c| c.value).product();
        assert!((product - b.ships[0].rates[0].amount).abs() < 1e-6 * product, "the steps still multiply out");
    }

    #[test]
    fn working_multiplies_out() {
        let d = data();
        let lib = vec![saved(&d, 1, METEOR_GNASHER)];
        let p = gnasher_pilot(&d);
        let r = work(&d, &one(&d, 1, "Kernite"), &lib, &|_| Some(p.clone()), Some(1));
        let s = &r.ships[0];
        let product: f64 = s.amount_chips.iter().map(|c| c.value).product();
        assert!(close(product, 519.39, 0.01), "{product} {:?}", s.amount_chips);
        assert_eq!(s.amount_chips[0].value, 120.0, "Modulated Strip Miner II base");
        let crystal = s.amount_chips.iter().find(|c| c.label == "Crystal").unwrap();
        assert!(close(crystal.value, 1.5, 1e-9));
        let cycle: f64 = s.cycle_chips.iter().map(|c| c.value).product();
        assert!(close(cycle, 33.66, 0.01), "{cycle}");
    }

    #[test]
    fn overrides_change_the_output() {
        let d = data();
        let lib = vec![saved(&d, 1, METEOR_GNASHER)];
        let p = gnasher_pilot(&d);
        let mut f = one(&d, 1, "Kernite");
        let before = work(&d, &f, &lib, &|_| Some(p.clone()), Some(1)).ships[0].rates[0].amount;
        f.ships[0].overrides.push(("miningAmount.crystal".into(), 1.0));
        let after = work(&d, &f, &lib, &|_| Some(p.clone()), Some(1)).ships[0].rates[0].amount;
        assert!(close(after, before / 1.5, 0.01), "{before} {after}");
    }

    #[test]
    fn the_porpoise_boosts_the_fleet() {
        let d = data();
        let lib = vec![saved(&d, 1, METEOR_GNASHER), saved(&d, 2, PORPOISE)];
        let gp = gnasher_pilot(&d);
        let bp = pilot(&d, &[("Industrial Command Ships", 4), ("Drone Interfacing", 4), ("Mining Drone Specialization", 3)]);
        let mut f = one(&d, 1, "Kernite");
        let mut b = Ship::new(2, PilotRef::Character(9), 1, 0);
        b.fit = Some(2);
        b.core = Some(false);
        f.ships.push(b);
        let pf = |p: PilotRef| Some(if p == PilotRef::AllV { gp.clone() } else { bp.clone() });
        let r = work(&d, &f, &lib, &pf, Some(1));
        assert_eq!(r.boosters, vec![1]);
        // validation 2: bursts get their charges (Optimization, Field Enhancement); 33.7 s → 23.4 s
        assert!(close(r.ships[0].rates[0].cycle, 23.4, 0.05), "{}", r.ships[0].rates[0].cycle);
        assert!(r.buffs.iter().any(|(n, v)| n.contains("Field Enhancement") && close(*v, 81.0, 1e-6)), "{:?}", r.buffs);
        assert_eq!(r.ships[1].bursts, vec![(6, true), (7, true)]);
        // the Porpoise's mining drones, core off: 108.41 m³ a minute each (validation 4), boosted or not
        let drones: Vec<&Rate> = r.ships[1].rates.iter().filter(|x| x.drone).collect();
        assert_eq!(drones.len(), 5);
        assert!(close(drones[0].amount, 108.41, 0.01), "{}", drones[0].amount);
        // the first burst gets Laser Optimization, the second Field Enhancement: switch that off and the range boost goes
        f.ships[1].bursts_off = vec![7];
        let r = work(&d, &f, &lib, &pf, Some(1));
        assert!(!r.buffs.iter().any(|(n, _)| n.contains("Field Enhancement")), "{:?}", r.buffs);
        // a charge chosen on the card: the first burst runs Field Enhancement instead
        f.ships[1].charges = vec![(6, d.type_by_name("Mining Laser Field Enhancement Charge").unwrap())];
        let r = work(&d, &f, &lib, &pf, Some(1));
        assert!(r.buffs.iter().any(|(n, _)| n.contains("Field Enhancement")), "{:?}", r.buffs);
        assert!(!r.buffs.iter().any(|(n, _)| n.contains("Optimization")), "{:?}", r.buffs);
    }

    #[test]
    fn gas_scoops_limited_by_skill() {
        let d = data();
        let scoop = d.type_by_name("Gas Cloud Scoop I").unwrap();
        let fit = Fit { ship: d.type_by_name("Pioneer").unwrap(), modules: vec![tetherworks_core::dogma::Module::new(scoop); 3], ..Default::default() };
        let lib = vec![SavedFit { id: 1, name: "Gas Ranger".into(), fit, role: None }];
        let p = pilot(&d, &[("Mining Destroyer", 2), ("Gas Cloud Harvesting", 1)]);
        let r = work(&d, &one(&d, 1, "Celadon Mykoserocin"), &lib, &|_| Some(p.clone()), Some(1));
        let s = &r.ships[0];
        assert_eq!(s.rates.len(), 1, "1 of 3 scoops runs at Gas Cloud Harvesting I");
        assert!(close(s.rates[0].cycle, 20.25, 1e-6));
        assert!(close(r.m3h, 10.0 * 3600.0 / 20.25, 0.01), "{}", r.m3h);
        assert!(close(r.units_h.unwrap(), r.m3h / 10.0, 1e-9), "Celadon is 10 m³ a unit");
        assert_eq!(r.crit_chance, 0.0);
        assert_eq!(r.residue_chance, 0.0);
    }

    #[test]
    fn ice_counts_units() {
        let d = data();
        let lib = vec![saved(&d, 1, FROST_FIEND)];
        let p = gnasher_pilot(&d);
        let r = work(&d, &one(&d, 1, "Blue Ice"), &lib, &|_| Some(p.clone()), Some(1));
        assert_eq!(r.ships[0].rates.len(), 2, "two ice harvesters; the Hobgoblins don't mine");
        let units = r.units_h.unwrap();
        assert!(close(units, r.m3h / 1000.0, 1e-9));
        // on ore it can't
        let r = work(&d, &one(&d, 1, "Veldspar"), &lib, &|_| Some(p.clone()), Some(1));
        assert_eq!(r.ships[0].cant.as_deref(), Some("Can't mine Veldspar"));
    }

    #[test]
    fn haulers_fill_faster_with_compression() {
        let d = data();
        let lib = vec![saved(&d, 1, METEOR_GNASHER), saved(&d, 2, PORPOISE), saved(&d, 3, DARK_STAR)];
        let hp = pilot(&d, &[("Transport Ships", 4)]);
        let mut f = one(&d, 1, "Veldspar");
        let mut b = Ship::new(2, PilotRef::Character(9), 1, 0);
        b.fit = Some(2);
        f.ships.push(b);
        let mut h = Ship::new(3, PilotRef::Character(8), 2, 0);
        h.fit = Some(3);
        f.ships.push(h);
        let pf = |p: PilotRef| Some(if p == PilotRef::Character(8) { hp.clone() } else { d.pilot_all(5) });
        let r = work(&d, &f, &lib, &pf, Some(1));
        let hauler = &r.ships[2];
        // validation 7: fleet hangar 60,000 m³ with Transport Ships IV; counted by default, cargo isn't
        assert_eq!(hauler.holds.len(), 2);
        assert!(close(hauler.holds[0].1, 60_000.0, 0.01) && hauler.holds[0].2);
        assert!(close(hauler.holds[1].1, 16_754.3, 0.1) && !hauler.holds[1].2);
        // core on by default: the Porpoise's ore compressor works on Veldspar, ÷100
        let (ratio, by, _) = r.compress.unwrap();
        assert_eq!(by, 1);
        assert!(close(ratio, 0.01, 1e-9));
        let (fill, raw) = hauler.fill.unwrap();
        assert!(close(raw, 60_000.0 / r.m3h, 1e-9));
        assert!(close(fill, raw * 100.0, 1e-6));
        // switched off: no compression
        f.compress = false;
        let r = work(&d, &f, &lib, &pf, Some(1));
        assert!(r.compress.is_none() && r.can_compress);
        // core off: the compressor can't run
        f.compress = true;
        f.ships[1].core = Some(false);
        assert!(!work(&d, &f, &lib, &pf, None).can_compress);
    }

    #[test]
    fn free_cells_and_saving() {
        let mut f = Fleet::new(1, "Ice night".into());
        f.ships.push(Ship::new(1, PilotRef::AllV, 0, 0));
        assert_eq!(f.free_cell(0, 0, None), (-1, -1));
        assert_eq!(f.free_cell(0, 0, Some(1)), (0, 0), "moving a ship onto its own cell");
        assert_eq!(f.free_cell(3, 2, None), (3, 2));
        let back: Vec<Fleet> = serde_json::from_str(&serde_json::to_string(&vec![f.clone()]).unwrap()).unwrap();
        assert_eq!(back, vec![f]);
        let old: Fleet = serde_json::from_str(r#"{"id":2,"name":"x"}"#).unwrap();
        assert!(old.compress && old.ships.is_empty());
    }
}
