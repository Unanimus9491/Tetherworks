//! EFT fits: the text EVE copies from the fitting window ("Copy to clipboard") and most fitting
//! tools read. Reading never fails: lines it can't place are handed back to show the user.

use std::collections::BTreeMap;

use tetherworks_core::dogma::{DogmaData, Fit, Module, Slot};

use crate::fits;

/// A fit read from EFT text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Read {
    pub name: String,
    pub fit: Fit,
    /// Fitting lines read (not counting blank lines, `[Empty … slot]` or cargo).
    pub read: usize,
    /// Fitting lines in the text.
    pub lines: usize,
    /// Lines that didn't match anything in the game data, as pasted.
    pub unknown: Vec<String>,
}

/// Why a paste couldn't be read at all.
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    /// No `[Ship, Name]` line at the top.
    NoHeader,
    /// The header names something that isn't a ship we know.
    UnknownShip(String),
}

impl Problem {
    pub fn message(&self) -> String {
        match self {
            Problem::NoHeader => "This doesn't look like an EFT fit: the first line should be [Ship, Fit name].".into(),
            Problem::UnknownShip(s) => format!("\"{s}\" isn't a ship in the game data."),
        }
    }
}

/// `Name x5` → ("Name", 5). A plain name → (name, None).
fn count(line: &str) -> (&str, Option<u32>) {
    if let Some((name, n)) = line.rsplit_once(" x")
        && let Ok(n) = n.trim().parse::<u32>()
    {
        return (name.trim(), Some(n));
    }
    (line, None)
}

pub fn read(data: &DogmaData, text: &str) -> Result<Read, Problem> {
    let mut lines = text.lines().map(str::trim).skip_while(|l| l.is_empty());
    let head = lines.next().ok_or(Problem::NoHeader)?;
    let inner = head.strip_prefix('[').and_then(|h| h.strip_suffix(']')).ok_or(Problem::NoHeader)?;
    let (ship_name, name) = inner.split_once(',').map_or((inner, ""), |(s, n)| (s.trim(), n.trim()));
    let ship = data.type_by_name(ship_name).filter(|&s| data.in_category(s, "Ship")).ok_or_else(|| Problem::UnknownShip(ship_name.to_string()))?;
    let mut out = Read { name: name.to_string(), fit: Fit { ship, ..Default::default() }, ..Default::default() };
    // Sections are split by blank lines. EFT puts the drone bay in the first section of counted
    // items and cargo after it. Cargo is skipped quietly: charges are assumed to be stocked.
    let mut section = 0;
    let mut blank = true;
    let mut drone_section: Option<usize> = None;
    let mut in_cargo = false;
    for line in lines {
        if line.is_empty() {
            blank = true;
            continue;
        }
        if blank {
            section += 1;
            blank = false;
        }
        if line.starts_with("[Empty") || line.starts_with("[empty") {
            continue;
        }
        let (line_body, offline) = match line.strip_suffix("/OFFLINE") {
            Some(l) => (l.trim(), true),
            None => (line, false),
        };
        let (body, n) = count(line_body);
        // "Module, Charge": the charge is after the last comma
        let (item, charge) = match body.rsplit_once(',') {
            Some((m, c)) if data.type_by_name(m).is_some() => (m.trim(), data.type_by_name(c)),
            _ => (body, None),
        };
        let id = data.type_by_name(item);
        let cat = id.map_or("", |t| data.category_name(t));
        let drone_bay = cat == "Drone" && n.is_some() && !in_cargo && drone_section.is_none_or(|s| s == section);
        if n.is_some() && !drone_bay || !matches!(cat, "" | "Module" | "Implant" | "Drone") || cat == "Drone" && n.is_none() {
            in_cargo = in_cargo || n.is_some();
            continue; // cargo
        }
        out.lines += 1;
        let Some(id) = id else {
            out.unknown.push(line.to_string());
            continue;
        };
        out.read += 1;
        match cat {
            "Module" => out.fit.modules.push(Module { type_id: id, charge, active: !offline }),
            "Implant" => out.fit.implants.push(id),
            _ => {
                drone_section = Some(section);
                out.fit.drones.extend(std::iter::repeat_n(id, n.unwrap_or(1) as usize));
            }
        }
    }
    fits::settle(data, &mut out.fit);
    Ok(out)
}

fn add(list: &mut Vec<(u32, u32)>, id: u32, n: u32) {
    match list.iter_mut().find(|(t, _)| *t == id) {
        Some((_, c)) => *c += n,
        None => list.push((id, n)),
    }
}

/// Drones as (type, count), in the order first fitted.
pub fn drone_counts(fit: &Fit) -> Vec<(u32, u32)> {
    let mut v = Vec::new();
    for &d in &fit.drones {
        add(&mut v, d, 1);
    }
    v
}

/// The fit as EFT text: low, medium, high, rigs, subsystems, implants, drones.
pub fn write(data: &DogmaData, name: &str, fit: &Fit) -> String {
    let mut s = format!("[{}, {}]\n", data.name(fit.ship), name);
    let order = [Slot::Low, Slot::Medium, Slot::High, Slot::Rig, Slot::Subsystem];
    let mut racks: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for m in &fit.modules {
        let rack = data.slot(m.type_id).and_then(|s| order.iter().position(|o| *o == s)).unwrap_or(2);
        let mut line = data.name(m.type_id);
        if let Some(c) = m.charge {
            line = format!("{line}, {}", data.name(c));
        }
        if !m.active {
            line.push_str(" /OFFLINE");
        }
        racks.entry(rack).or_default().push(line);
    }
    for (i, slot) in order.iter().enumerate() {
        if *slot == Slot::Subsystem && !racks.contains_key(&i) {
            continue;
        }
        for line in racks.get(&i).into_iter().flatten() {
            s.push_str(line);
            s.push('\n');
        }
        s.push('\n');
    }
    for imp in &fit.implants {
        s.push_str(&data.name(*imp));
        s.push('\n');
    }
    if !fit.implants.is_empty() {
        s.push('\n');
    }
    for (d, n) in drone_counts(fit) {
        s.push_str(&format!("{} x{n}\n", data.name(d)));
    }
    s.trim_end().to_string() + "\n"
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn data() -> DogmaData {
        serde_json::from_str(include_str!("../../core/tests/dogma_fixture.json")).unwrap()
    }

    pub const PORPOISE: &str = "[Porpoise, Roid Command]
Co-Processor II
Damage Control II

Large Shield Extender II
Large Shield Extender II
Multispectrum Shield Hardener II
Multispectrum Shield Hardener II

Mining Foreman Burst II
Mining Foreman Burst II
Medium Asteroid Ore Compressor I
Medium Industrial Core II

Medium Command Processor I
Medium Drone Mining Augmentor I
Medium Drone Mining Augmentor II

Hobgoblin II x5
Mining Drone II x5

Mining Laser Field Enhancement Charge x548
Mining Laser Optimization Charge x547
";

    pub const METEOR_GNASHER: &str = "[Hulk, Meteor Gnasher]
Mining Laser Upgrade II
Mining Laser Upgrade II
Mining Laser Upgrade II

Mining Survey Chipset II
Compact Multispectrum Shield Hardener
Compact Multispectrum Shield Hardener
Medium Shield Extender II

Modulated Strip Miner II
Modulated Strip Miner II




Hobgoblin I x5
Mining Drone I x5

Complex Asteroid Mining Crystal Type A I x4
Simple Asteroid Mining Crystal Type A I x4
Coherent Asteroid Mining Crystal Type A I x3
";

    pub const FROST_FIEND: &str = "[Retriever, Frost Fiend II]
Ice Harvester Upgrade II
Ice Harvester Upgrade II
Ice Harvester Upgrade II

Mining Survey Chipset II
10MN Y-S8 Compact Afterburner

Ice Harvester II
Ice Harvester II




Hobgoblin I x5
";

    pub const DARK_STAR: &str = "[Occator, Dark Star]
Expanded Cargohold II
Expanded Cargohold II
Expanded Cargohold II
Expanded Cargohold II
Expanded Cargohold II
Expanded Cargohold II

Medium Micro Jump Drive
10MN Y-S8 Compact Afterburner
50MN Y-T8 Compact Microwarpdrive

Improved Cloaking Device II
Interdiction Nullifier II

Medium Hyperspatial Velocity Optimizer II
Medium Hyperspatial Velocity Optimizer II
";

    pub const IDEAL_HULK: &str = "[Hulk, Ideal Hulk]
Mining Laser Upgrade II
Mining Laser Upgrade II
Mining Laser Upgrade II

Multispectrum Shield Hardener II
Multispectrum Shield Hardener II
Large F-S9 Regolith Compact Shield Extender
Mining Survey Chipset II

Modulated Strip Miner II
Modulated Strip Miner II

Medium Processor Overclocking Unit I
Medium EM Shield Reinforcer II
";

    pub const ALL: [&str; 5] = [PORPOISE, METEOR_GNASHER, FROST_FIEND, DARK_STAR, IDEAL_HULK];

    #[test]
    fn reads_every_line_of_unans_fits() {
        let d = data();
        for text in ALL {
            let r = read(&d, text).unwrap();
            assert!(r.unknown.is_empty(), "{}: {:?}", r.name, r.unknown);
            assert_eq!(r.read, r.lines, "{}", r.name);
        }
    }

    #[test]
    fn skips_cargo_quietly() {
        let d = data();
        let r = read(&d, METEOR_GNASHER).unwrap();
        assert_eq!(r.name, "Meteor Gnasher");
        assert_eq!(d.name(r.fit.ship), "Hulk");
        assert_eq!(r.fit.modules.len(), 9);
        assert_eq!(r.fit.drones.len(), 10, "Hobgoblin I x5 + Mining Drone I x5");
        assert_eq!(r.lines, 11, "9 modules and 2 drone lines; the crystals in cargo aren't counted");
        let p = read(&d, PORPOISE).unwrap();
        assert_eq!(p.fit.drones.len(), 10);
        assert_eq!(p.lines, 15, "nor the burst charges");
        let bursts: Vec<String> = p.fit.modules.iter().filter_map(|m| m.charge).map(|c| d.name(c)).collect();
        assert_eq!(bursts, ["Mining Laser Optimization Charge", "Mining Laser Field Enhancement Charge"], "bursts get charges in order");
    }

    #[test]
    fn modules_land_in_their_racks() {
        let d = data();
        let r = read(&d, PORPOISE).unwrap();
        let in_rack = |s: Slot| r.fit.modules.iter().filter(|m| d.slot(m.type_id) == Some(s)).count();
        assert_eq!((in_rack(Slot::High), in_rack(Slot::Medium), in_rack(Slot::Low), in_rack(Slot::Rig)), (4, 4, 2, 3));
    }

    #[test]
    fn loaded_charges_offline_modules_and_unknown_lines() {
        let d = data();
        let text = "[Hulk, Test]\nModulated Strip Miner II, Coherent Asteroid Mining Crystal Type A I\nMining Laser Upgrade II /OFFLINE\n[Empty Low slot]\nNot A Real Module\n";
        let r = read(&d, text).unwrap();
        assert_eq!(r.fit.modules[0].charge, None, "crystals aren't kept: the planner picks one for the ore");
        assert!(!r.fit.modules[1].active);
        assert_eq!((r.read, r.lines), (2, 3));
        assert_eq!(r.unknown, vec!["Not A Real Module".to_string()]);
        assert_eq!(read(&d, "Hulk\nfoo"), Err(Problem::NoHeader));
        assert_eq!(read(&d, "[Titanic, X]"), Err(Problem::UnknownShip("Titanic".into())));
    }

    #[test]
    fn writes_back_what_it_read() {
        let d = data();
        for text in ALL {
            let r = read(&d, text).unwrap();
            let again = read(&d, &write(&d, &r.name, &r.fit)).unwrap();
            assert_eq!((&again.fit, &again.name), (&r.fit, &r.name));
        }
    }
}
