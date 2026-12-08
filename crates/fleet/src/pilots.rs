//! Hypothetical pilots: saved, named pilots ("T1 Retriever", "Max Hulk") with skill levels you set,
//! shared by every fleet. Skills not set are at V.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use tetherworks_core::dogma::{DogmaData, Func, Pilot};

use crate::fits::SavedFit;
use crate::fleets::{Fleet, PilotRef};

pub const PILOTS_FILE: &str = "fleet_pilots.json";
/// The first saved pilot, which every older All V ship becomes.
pub const ALL_V_NAME: &str = "All V pilot";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hypo {
    pub id: u64,
    pub name: String,
    /// Skills below V (anything not listed is at V).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub levels: BTreeMap<u32, u8>,
}

impl Hypo {
    pub fn new(id: u64, name: String) -> Self {
        Hypo { id, name, levels: BTreeMap::new() }
    }

    /// Their skills: every skill at V, then the ones set lower.
    pub fn pilot(&self, d: &DogmaData) -> Pilot {
        let mut p = d.pilot_all(5);
        for (s, l) in &self.levels {
            p.skills.insert(*s, *l);
        }
        p
    }

    pub fn level(&self, skill: u32) -> u8 {
        self.levels.get(&skill).copied().unwrap_or(5)
    }

    /// Sets a level (V is kept as "not listed").
    pub fn set(&mut self, skill: u32, level: u8) {
        if level >= 5 {
            self.levels.remove(&skill);
        } else {
            self.levels.insert(skill, level);
        }
    }

    pub fn below_v(&self) -> usize {
        self.levels.len()
    }

    /// The line under the name in the sidebar.
    pub fn note(&self) -> String {
        match self.below_v() {
            0 => "Hypothetical · all V".into(),
            1 => "Hypothetical · 1 skill below V".into(),
            n => format!("Hypothetical · {n} skills below V"),
        }
    }

    /// The avatar letter.
    pub fn initial(&self) -> String {
        self.name.trim().chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into())
    }
}

/// Another pilot (not `except`) already has this name (case and spaces at the ends ignored).
pub fn name_taken(pilots: &[Hypo], name: &str, except: Option<u64>) -> bool {
    let n = name.trim().to_lowercase();
    pilots.iter().any(|p| Some(p.id) != except && p.name.trim().to_lowercase() == n)
}

/// A name for a new pilot: "Pilot 1", "Pilot 2"… or "<name> copy", "<name> copy 2"…
pub fn free_name(pilots: &[Hypo], base: &str, numbered: bool) -> String {
    if !numbered && !name_taken(pilots, base, None) {
        return base.to_string();
    }
    (if numbered { 1 } else { 2 }..).map(|n| format!("{base} {n}")).find(|n| !name_taken(pilots, n, None)).unwrap_or_default()
}

pub fn next_id(pilots: &[Hypo]) -> u64 {
    pilots.iter().map(|p| p.id).max().unwrap_or(0) + 1
}

/// A first run gets the All V pilot; ships saved as All V pilots move onto it (made again if it was
/// deleted). Returns (pilots changed, fleets changed).
pub fn settle(pilots: &mut Vec<Hypo>, first_run: bool, fleets: &mut [Fleet]) -> (bool, bool) {
    let mut pilots_changed = false;
    if first_run {
        pilots.push(Hypo::new(next_id(pilots), ALL_V_NAME.into()));
        pilots_changed = true;
    }
    let old = fleets.iter().any(|f| f.ships.iter().any(|s| s.pilot == PilotRef::AllV));
    if !old {
        return (pilots_changed, false);
    }
    let id = match pilots.iter().find(|p| p.levels.is_empty() && p.name == ALL_V_NAME) {
        Some(p) => p.id,
        None => {
            let p = Hypo::new(next_id(pilots), free_name(pilots, ALL_V_NAME, false));
            let id = p.id;
            pilots.push(p);
            pilots_changed = true;
            id
        }
    };
    for f in fleets.iter_mut() {
        for s in &mut f.ships {
            if s.pilot == PilotRef::AllV {
                s.pilot = PilotRef::Hypo(id);
            }
        }
    }
    (pilots_changed, true)
}

/// Deletes a pilot and takes their ships off every board. Returns the ship IDs removed.
pub fn delete(pilots: &mut Vec<Hypo>, id: u64, fleets: &mut [Fleet]) -> Vec<u64> {
    pilots.retain(|p| p.id != id);
    let mut gone = vec![];
    for f in fleets {
        gone.extend(f.ships.iter().filter(|s| s.pilot == PilotRef::Hypo(id)).map(|s| s.id));
        f.ships.retain(|s| s.pilot != PilotRef::Hypo(id));
    }
    gone
}

/// The skills the skill editor lists: the skills the hulls, modules, drones (and the crystals or
/// charges those modules can load) in your saved fits need, and the skills that change those items
/// (their effects apply to items needing one of those skills: Astrogeology on mining lasers, say).
pub fn planner_skills(d: &DogmaData, fits: &[SavedFit]) -> Vec<u32> {
    let mut items: BTreeSet<u32> = BTreeSet::new();
    for f in fits {
        items.insert(f.fit.ship);
        for m in &f.fit.modules {
            items.insert(m.type_id);
            items.extend(d.charges_for(m.type_id));
        }
        items.extend(&f.fit.drones);
    }
    let needed: BTreeSet<u32> = items.iter().flat_map(|t| d.required_skills(*t)).map(|(s, _)| s).collect();
    let mut out = needed.clone();
    for s in d.skills() {
        let Some(t) = d.types.get(&s) else { continue };
        let changes_ours = t.effects.iter().filter_map(|e| d.effects.get(e)).flat_map(|e| &e.mods).any(|m| {
            matches!(m.func, Func::LocationSkill | Func::OwnerSkill) && m.skill.is_some_and(|k| needed.contains(&if k < 0 { s } else { k as u32 }))
        });
        if changes_ours {
            out.insert(s);
        }
    }
    let mut v: Vec<u32> = out.into_iter().collect();
    v.sort_by_cached_key(|s| (d.group_name(*s).to_lowercase(), d.name(*s).to_lowercase()));
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eft::tests::*;
    use crate::fleets::Ship;

    #[test]
    fn levels_and_names() {
        let d = data();
        let mut p = Hypo::new(1, "Max Hulk".into());
        let ex = d.type_by_name("Exhumers").unwrap();
        assert_eq!(p.level(ex), 5);
        assert_eq!(p.note(), "Hypothetical · all V");
        p.set(ex, 3);
        assert_eq!(p.pilot(&d).skills[&ex], 3);
        assert_eq!(p.note(), "Hypothetical · 1 skill below V");
        p.set(ex, 5);
        assert!(p.levels.is_empty(), "V isn't stored");
        let list = vec![p, Hypo::new(2, "Pilot 1".into())];
        assert!(name_taken(&list, " max hulk ", None));
        assert!(!name_taken(&list, "Max Hulk", Some(1)), "its own name");
        assert_eq!(free_name(&list, "Pilot", true), "Pilot 2");
        assert_eq!(free_name(&list, "Max Hulk copy", false), "Max Hulk copy");
        assert_eq!(free_name(&list, "Max Hulk", false), "Max Hulk 2");
    }

    #[test]
    fn all_v_ships_move_onto_the_all_v_pilot() {
        let mut f = Fleet::new(1, "Old".into());
        f.ships.push(Ship::new(1, PilotRef::AllV, 0, 0));
        f.ships.push(Ship::new(2, PilotRef::Character(7), 1, 0));
        let mut fleets = vec![f];
        let mut pilots = vec![];
        assert_eq!(settle(&mut pilots, true, &mut fleets), (true, true));
        assert_eq!(pilots, vec![Hypo::new(1, ALL_V_NAME.into())]);
        assert_eq!(fleets[0].ships[0].pilot, PilotRef::Hypo(1));
        assert_eq!(settle(&mut pilots, false, &mut fleets), (false, false), "nothing left to move");
        // deleting a pilot takes their ships off the board
        assert_eq!(delete(&mut pilots, 1, &mut fleets), vec![1]);
        assert!(pilots.is_empty());
        assert_eq!(fleets[0].ships.len(), 1);
        // an old All V ship after the All V pilot was deleted brings it back
        fleets[0].ships.push(Ship::new(3, PilotRef::AllV, 2, 0));
        assert_eq!(settle(&mut pilots, false, &mut fleets), (true, true));
        assert_eq!(pilots[0].name, ALL_V_NAME);
    }

    #[test]
    fn the_editor_lists_skills_the_planner_uses() {
        let d = data();
        let r = crate::eft::read(&d, METEOR_GNASHER).unwrap();
        let fits = vec![SavedFit { id: 1, name: r.name, fit: r.fit, role: None }];
        let list = planner_skills(&d, &fits);
        for n in ["Exhumers", "Mining", "Mining Barge", "Astrogeology", "Mining Exploitation"] {
            assert!(list.contains(&d.type_by_name(n).unwrap()), "{n}");
        }
        for n in ["Corporation Management", "Hull Upgrades"] {
            if let Some(id) = d.type_by_name(n) {
                assert!(!list.contains(&id), "{n} doesn't belong");
            }
        }
        assert!(list.len() < d.skills().count() / 3, "{} of {}", list.len(), d.skills().count());
    }
}
