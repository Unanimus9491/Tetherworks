//! The fit library: saved fits, what role each plays on the fleet board, and the holds a hauler has.

use serde::{Deserialize, Serialize};
use tetherworks_core::dogma::{Calc, DogmaData, Fit, MINING_ATTRS, Pilot};

pub const FITS_FILE: &str = "fleet_fits.json";

/// What a ship does on the fleet board. Set by its fit (detected, or chosen on the Fits screen).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Role {
    Booster,
    Miner,
    Hauler,
    Guard,
}

impl Role {
    pub const ALL: [Role; 4] = [Role::Booster, Role::Miner, Role::Hauler, Role::Guard];

    pub fn label(self) -> &'static str {
        match self {
            Role::Booster => "Booster",
            Role::Miner => "Miner",
            Role::Hauler => "Hauler",
            Role::Guard => "Guard",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedFit {
    pub id: u64,
    pub name: String,
    pub fit: Fit,
    /// Chosen on the Fits screen; None = use the detected role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
}

/// Which crystal a ship runs: tech I or II, type A, B or C, chosen per ship on the fleet board (pilots'
/// skills differ). The planner loads the one made for the ore being mined (charges are assumed stocked).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Crystal {
    pub tech: u8,
    pub kind: char,
}

impl Default for Crystal {
    fn default() -> Self {
        Crystal { tech: 1, kind: 'A' }
    }
}

impl Crystal {
    /// Read from a crystal's name: "Coherent Asteroid Mining Crystal Type B II" → II / B.
    pub fn of(d: &DogmaData, charge: u32) -> Option<Crystal> {
        let name = d.name(charge);
        let kind = name.split("Type ").nth(1).and_then(|t| t.chars().next()).filter(|c| matches!(c, 'A' | 'B' | 'C'))?;
        Some(Crystal { tech: if name.ends_with(" II") { 2 } else { 1 }, kind })
    }

    pub fn label(self) -> String {
        format!("{} / {}", if self.tech == 2 { "II" } else { "I" }, self.kind)
    }
}

/// A charge is a crystal: it says which ores it's made for.
pub fn is_crystal(d: &DogmaData, charge: u32) -> bool {
    d.base(charge, "specializationAsteroidTypeList").is_some()
}

/// A mining module that loads crystals (strip miners, Modulated miners…).
pub fn takes_crystals(d: &DogmaData, module: u32) -> bool {
    d.charges_for(module).iter().any(|&c| is_crystal(d, c))
}

/// The crystal a module loads for an ore, closest to the choice: same tech and type, else same type,
/// else any made for the ore. None if no crystal suits the ore.
pub fn crystal_for(d: &DogmaData, module: u32, ore: u32, choice: Crystal) -> Option<u32> {
    let suits: Vec<(u32, Option<Crystal>)> = d
        .charges_for(module)
        .into_iter()
        .filter(|&c| d.base(c, "specializationAsteroidTypeList").and_then(|l| d.type_lists.get(&(l as u32))).is_some_and(|l| l.types.contains(&ore)))
        .map(|c| (c, Crystal::of(d, c)))
        .collect();
    suits
        .iter()
        .find(|(_, k)| *k == Some(choice))
        .or_else(|| suits.iter().find(|(_, k)| k.is_some_and(|k| k.kind == choice.kind)))
        .or_else(|| suits.first())
        .map(|(c, _)| *c)
}

/// Burst charges in the order bursts get them when none is chosen.
const BURST_ORDER: [&str; 3] = ["Optimization", "Field Enhancement", "Preservation"];

/// Gives each mining burst without a charge a different one (Laser Optimization, then Field
/// Enhancement, then Equipment Preservation) and takes loaded crystals off their modules: crystals and
/// burst charges are chosen per ship on the fleet board; these are the starting choices.
pub fn settle(d: &DogmaData, fit: &mut Fit) {
    for m in &mut fit.modules {
        if m.charge.is_some_and(|c| is_crystal(d, c)) {
            m.charge = None;
        }
    }
    let mut used: Vec<u32> = fit.modules.iter().filter(|m| is_mining_burst(d, m.type_id)).filter_map(|m| m.charge).collect();
    for m in &mut fit.modules {
        if !is_mining_burst(d, m.type_id) || m.charge.is_some() {
            continue;
        }
        let mut options = d.charges_for(m.type_id);
        options.sort_by_key(|&c| BURST_ORDER.iter().position(|w| d.name(c).contains(w)).unwrap_or(BURST_ORDER.len()));
        if let Some(&c) = options.iter().find(|c| !used.contains(c)) {
            m.charge = Some(c);
            used.push(c);
        }
    }
}

/// What a module is to the planner, if anything. Shown as a gold tag on the Fits screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counts {
    Mining,
    Burst,
    Compressor,
    /// Changes something the planner works out (yield, cycle time, holds, bursts…).
    Bonus,
}

impl Counts {
    pub fn label(self) -> &'static str {
        match self {
            Counts::Mining => "Mining",
            Counts::Burst => "Burst",
            Counts::Compressor => "Compressor",
            Counts::Bonus => "Counts",
        }
    }
}

pub fn counts(d: &DogmaData, type_id: u32) -> Option<Counts> {
    if d.base(type_id, "miningAmount").is_some_and(|v| v > 0.0) {
        return Some(Counts::Mining);
    }
    if is_mining_burst(d, type_id) {
        return Some(Counts::Burst);
    }
    if d.base(type_id, "compressibleItemsTypeList").is_some_and(|v| v > 0.0) {
        return Some(Counts::Compressor);
    }
    // anything that changes a mining figure: yield, cycle, range, crits, residue, holds, bursts…
    let mining: Vec<u32> = MINING_ATTRS.iter().filter_map(|n| d.attr(n)).collect();
    let changes = |e: &u32| d.effects.get(e).is_some_and(|e| e.mods.iter().any(|m| mining.contains(&m.modified)));
    d.types.get(&type_id).is_some_and(|t| t.effects.iter().any(changes)).then_some(Counts::Bonus)
}

/// A command burst that loads a charge giving a mining buff (not shield or armor bursts).
pub fn is_mining_burst(d: &DogmaData, type_id: u32) -> bool {
    if d.base(type_id, "warfareBuff1Value").is_none() {
        return false;
    }
    let ids: Vec<u32> = (1..=4).filter_map(|n| d.attr(&format!("warfareBuff{n}ID"))).collect();
    d.charges_for(type_id).iter().any(|&c| {
        d.types.get(&c).is_some_and(|t| t.attrs.iter().any(|(a, v)| ids.contains(a) && d.buffs.get(&(*v as u32)).is_some_and(|b| b.name.contains("Mining"))))
    })
}

/// A ship's holds that a hauler can fill, with an all-V pilot: (label, m³), largest kind first.
pub fn holds(d: &DogmaData, fit: &Fit) -> Vec<(&'static str, f64)> {
    holds_for(d, fit, &d.pilot_all(5))
}

/// A ship's holds with a given pilot: (label, m³), largest kind first.
pub fn holds_for(d: &DogmaData, fit: &Fit, pilot: &Pilot) -> Vec<(&'static str, f64)> {
    let c = Calc::new(d, fit, pilot, &[]);
    [("Fleet hangar", "fleetHangarCapacity"), ("Ore hold", "generalMiningHoldCapacity"), ("Cargo hold", "capacity")]
        .into_iter()
        .filter(|(_, a)| d.attr(a).is_some())
        .map(|(l, a)| (l, c.get(c.ship, a)))
        .filter(|(_, v)| *v > 0.0)
        .collect()
}

/// Cargo this big on its own makes a ship a hauler (an Occator or a Miasmos, not a cruiser).
const HAULER_CARGO: f64 = 5_000.0;

/// The role a fit plays, and why, in a few words.
pub fn detect(d: &DogmaData, fit: &Fit) -> (Role, String) {
    let bursts = fit.modules.iter().filter(|m| is_mining_burst(d, m.type_id)).count();
    if bursts > 0 {
        return (Role::Booster, plural(bursts, "mining burst", "mining bursts") + " fitted");
    }
    let miners = fit.modules.iter().filter(|m| counts(d, m.type_id) == Some(Counts::Mining)).count();
    if miners > 0 {
        let kind =
            fit.modules.iter().find(|m| counts(d, m.type_id) == Some(Counts::Mining)).map(|m| d.group_name(m.type_id).to_lowercase()).unwrap_or_default();
        return (Role::Miner, format!("{} fitted ({kind})", plural(miners, "mining module", "mining modules")));
    }
    let drones = fit.drones.iter().filter(|t| d.base(**t, "miningAmount").is_some_and(|v| v > 0.0)).count();
    if drones > 0 {
        return (Role::Miner, plural(drones, "mining drone", "mining drones"));
    }
    let h = holds(d, fit);
    if let Some((label, m3)) = h.iter().find(|(l, _)| *l != "Cargo hold") {
        return (Role::Hauler, format!("{label} {} m³, no mining modules", tetherworks_core::widgets::thousands(m3.round() as u64)));
    }
    if let Some((_, m3)) = h.iter().find(|(_, v)| *v >= HAULER_CARGO) {
        return (Role::Hauler, format!("Cargo hold {} m³, no mining modules", tetherworks_core::widgets::thousands(m3.round() as u64)));
    }
    (Role::Guard, "No mining modules, bursts or big holds".into())
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl SavedFit {
    pub fn role(&self, d: &DogmaData) -> Role {
        self.role.unwrap_or_else(|| detect(d, &self.fit).0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eft::{self, tests::*};

    fn fit(d: &DogmaData, text: &str) -> Fit {
        eft::read(d, text).unwrap().fit
    }

    #[test]
    fn roles_come_from_the_fit() {
        let d = data();
        assert_eq!(detect(&d, &fit(&d, PORPOISE)), (Role::Booster, "2 mining bursts fitted".into()));
        assert_eq!(detect(&d, &fit(&d, METEOR_GNASHER)).0, Role::Miner);
        let (role, why) = detect(&d, &fit(&d, FROST_FIEND));
        assert_eq!(role, Role::Miner);
        assert!(why.starts_with("2 mining modules"), "{why}");
        let (role, why) = detect(&d, &fit(&d, DARK_STAR));
        assert_eq!(role, Role::Hauler);
        assert_eq!(why, "Fleet hangar 62,500 m³, no mining modules", "all-V pilot");
        // an empty Hulk still has its ore hold
        let empty = Fit { ship: d.type_by_name("Hulk").unwrap(), ..Default::default() };
        let (role, why) = detect(&d, &empty);
        assert_eq!(role, Role::Hauler);
        assert!(why.starts_with("Ore hold"), "{why}");
    }

    #[test]
    fn the_chosen_role_wins() {
        let d = data();
        let mut f = SavedFit { id: 1, name: "Roid Command".into(), fit: fit(&d, PORPOISE), role: None };
        assert_eq!(f.role(&d), Role::Booster);
        f.role = Some(Role::Hauler);
        assert_eq!(f.role(&d), Role::Hauler);
    }

    #[test]
    fn hauler_holds() {
        let d = data();
        let h = holds(&d, &fit(&d, DARK_STAR));
        assert_eq!(h.iter().map(|x| x.0).collect::<Vec<_>>(), ["Fleet hangar", "Cargo hold"]);
        assert!((h[0].1 - 62_500.0).abs() < 0.01, "Transport Ships V: {}", h[0].1);
    }

    #[test]
    fn module_tags() {
        let d = data();
        let id = |n: &str| d.type_by_name(n).unwrap();
        assert_eq!(counts(&d, id("Modulated Strip Miner II")), Some(Counts::Mining));
        assert_eq!(counts(&d, id("Mining Foreman Burst II")), Some(Counts::Burst));
        assert_eq!(counts(&d, id("Medium Asteroid Ore Compressor I")), Some(Counts::Compressor));
        assert_eq!(counts(&d, id("Mining Laser Upgrade II")), Some(Counts::Bonus));
        assert_eq!(counts(&d, id("Damage Control II")), None);
    }

    #[test]
    fn library_round_trips() {
        let d = data();
        let v = vec![SavedFit { id: 7, name: "Dark Star".into(), fit: fit(&d, DARK_STAR), role: Some(Role::Hauler) }];
        let back: Vec<SavedFit> = serde_json::from_str(&serde_json::to_string(&v).unwrap()).unwrap();
        assert_eq!(back, v);
    }
}
