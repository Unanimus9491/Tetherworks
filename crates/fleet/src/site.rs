//! Clear a site: a survey scanner paste read into rocks, and how long a saved fleet takes to clear
//! them, ore by ore, with hauler loads.

use serde::{Deserialize, Serialize};
use tetherworks_core::dogma::{DogmaData, Pilot};

use crate::fits::{Role, SavedFit};
use crate::fleets::{self, Fleet, PilotRef};

pub const SITE_FILE: &str = "fleet_site.json";

/// The last scan pasted, and the fleet chosen for it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SiteSave {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub fleet: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rock {
    pub ore: u32,
    pub units: u64,
    pub m3: f64,
    /// The scanner's value (information only).
    pub isk: f64,
    /// Metres.
    pub distance: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scan {
    pub rocks: Vec<Rock>,
    /// Lines that looked like rocks.
    pub lines: usize,
    /// Lines whose name isn't an ore, ice or gas in the game data.
    pub unknown: Vec<String>,
}

/// A number as any EVE client shows it: "1,192", "2.384", "1 192", "379,000.00", "379.000,00".
/// A separator followed by exactly three digits is a thousands separator; otherwise it's the decimal point.
pub fn number(s: &str) -> Option<f64> {
    // the number comes before any unit ("m3", "ISK", "km")
    let s = s.split(|c: char| c.is_alphabetic()).next().unwrap_or("");
    let kept: String = s.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == ',').collect();
    if !kept.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let (int, frac) = match kept.rfind(['.', ',']) {
        Some(p) if kept.len() - p - 1 != 3 => (&kept[..p], &kept[p + 1..]),
        _ => (kept.as_str(), ""),
    };
    let int: String = int.chars().filter(char::is_ascii_digit).collect();
    format!("{}.{}", if int.is_empty() { "0" } else { &int }, if frac.is_empty() { "0" } else { frac }).parse().ok()
}

/// "26 km", "3,009 m", "1.2 AU" → metres.
fn distance(s: &str) -> Option<f64> {
    let v = number(s)?;
    let unit = s.trim().rsplit(|c: char| c.is_whitespace() || c.is_ascii_digit()).next().unwrap_or("").to_lowercase();
    Some(match unit.as_str() {
        "km" => v * 1000.0,
        "au" => v * 149_597_870_700.0,
        _ => v,
    })
}

/// Reads the survey scanner's copy: one rock per line, tab-separated name, quantity, volume, value,
/// distance. Group headers aren't copied by the game; anything without a tab is ignored.
pub fn parse(d: &DogmaData, text: &str) -> Scan {
    let mut out = Scan::default();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let cols: Vec<&str> = line.split('\t').map(str::trim).collect();
        if cols.len() < 2 {
            continue;
        }
        out.lines += 1;
        let ore = d.type_by_name(cols[0]).filter(|t| d.volumes.contains_key(t));
        let units = number(cols[1]).map(|v| v.round() as u64);
        let (Some(ore), Some(units)) = (ore, units) else {
            out.unknown.push(line.to_string());
            continue;
        };
        // units × the ore's volume (the scanner's own m³ are rounded); the pasted volume if that's missing
        let vol = d.volumes.get(&ore).copied().unwrap_or(0.0);
        let m3 = if vol > 0.0 { units as f64 * vol } else { cols.get(2).and_then(|c| number(c)).unwrap_or(0.0) };
        let isk = cols.get(3).and_then(|c| number(c)).unwrap_or(0.0);
        let dist = cols.get(4).and_then(|c| distance(c)).unwrap_or(0.0);
        out.rocks.push(Rock { ore, units, m3, isk, distance: dist });
    }
    out
}

/// One ore in the scan, worked out for the fleet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OreLine {
    pub ore: u32,
    pub rocks: usize,
    pub units: u64,
    pub m3: f64,
    pub isk: f64,
    /// m³ per hour the fleet takes out of the rocks (mined + lost to residue).
    pub mined_h: f64,
    pub wasted_h: f64,
    /// Hours to clear; None if nothing in the fleet can mine it.
    pub hours: Option<f64>,
    /// Ships that can't mine this ore (indices into the fleet).
    pub cant: Vec<usize>,
    /// Compressed volume ÷ raw, if compressing.
    pub compress: Option<f64>,
    /// Each ship's m³ per hour on this ore (crit bonus included).
    pub ship_m3h: Vec<f64>,
    /// The crystal each ship loads for it (first crystal-taking module), if any.
    pub crystals: Vec<Option<u32>>,
}

impl OreLine {
    pub fn depletion(&self) -> f64 {
        self.mined_h + self.wasted_h
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SiteResult {
    /// Biggest first (by m³).
    pub ores: Vec<OreLine>,
    /// Hours to clear everything the fleet can mine (best case: no time between rocks).
    pub hours: f64,
    /// Some ore in the scan nothing in the fleet can mine.
    pub missing: bool,
    pub units: u64,
    pub m3: f64,
    pub isk: f64,
    /// Where the ore goes: (ship index, hold, m³) — haulers' chosen holds and boosters' fleet hangars and ore holds.
    pub storage: Vec<(usize, &'static str, f64)>,
    /// m³ to haul once compressed (ores no compressor covers stay as they are).
    pub hauled_m3: f64,
    /// A compressor is in use for at least one ore.
    pub compressing: bool,
}

impl SiteResult {
    pub fn storage_m3(&self) -> f64 {
        self.storage.iter().map(|s| s.2).sum()
    }

    /// Loads to haul `m3` with every hold counted; None without holds.
    pub fn loads(&self, m3: f64) -> Option<u64> {
        let s = self.storage_m3();
        (s > 0.0).then(|| (m3 / s).ceil().max(1.0) as u64)
    }
}

/// How long `fleet` takes to clear `scan`: each ore worked out on its own (its own crystals, who can
/// mine it, compression), residue taking ore out of the rocks faster, crit bonus ore not.
pub fn clear(d: &DogmaData, scan: &Scan, fleet: &Fleet, library: &[SavedFit], pilot: &dyn Fn(PilotRef) -> Option<Pilot>) -> SiteResult {
    let mut out = SiteResult::default();
    let mut ores: Vec<OreLine> = vec![];
    for r in &scan.rocks {
        let line = match ores.iter_mut().find(|o| o.ore == r.ore) {
            Some(l) => l,
            None => {
                ores.push(OreLine { ore: r.ore, ..Default::default() });
                ores.last_mut().expect("just pushed")
            }
        };
        line.rocks += 1;
        line.units += r.units;
        line.m3 += r.m3;
        line.isk += r.isk;
        out.units += r.units;
        out.m3 += r.m3;
        out.isk += r.isk;
    }
    ores.sort_by(|a, b| b.m3.total_cmp(&a.m3));
    for (k, line) in ores.iter_mut().enumerate() {
        let mut f = fleet.clone();
        f.target = Some(line.ore);
        let res = fleets::work(d, &f, library, pilot, None);
        line.mined_h = res.ships.iter().flat_map(|s| &s.rates).map(fleets::Rate::mined_per_hour).sum();
        line.wasted_h = res.ships.iter().flat_map(|s| &s.rates).map(fleets::Rate::wasted_per_hour).sum();
        line.cant = res.ships.iter().enumerate().filter(|(_, s)| s.cant.is_some()).map(|(i, _)| i).collect();
        line.compress = res.compress.map(|c| c.0);
        line.ship_m3h = res.ships.iter().map(|s| s.m3h).collect();
        line.crystals = res
            .ships
            .iter()
            .map(|s| s.fit.as_ref().and_then(|f| f.modules.iter().find(|m| crate::fits::takes_crystals(d, m.type_id)).and_then(|m| m.charge)))
            .collect();
        line.hours = (line.depletion() > 0.0).then(|| line.m3 / line.depletion());
        if k == 0 {
            for (i, s) in res.ships.iter().enumerate() {
                match s.role {
                    Some(Role::Hauler) => out.storage.extend(s.holds.iter().filter(|h| h.2).map(|h| (i, h.0, h.1))),
                    Some(Role::Booster) => out.storage.extend(s.storage.iter().map(|h| (i, h.0, h.1))),
                    _ => {}
                }
            }
        }
    }
    out.missing = ores.iter().any(|o| o.hours.is_none());
    out.hours = ores.iter().filter_map(|o| o.hours).sum();
    out.hauled_m3 = ores.iter().map(|o| o.m3 * o.compress.unwrap_or(1.0)).sum();
    out.compressing = ores.iter().any(|o| o.compress.is_some());
    out.ores = ores;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eft::{self, tests::*};
    use crate::fleets::Ship;

    const HOME_BELT: &str = "Jaspet\t1,192\t2,384 m3\t379,000.00 ISK\t26 km
Jaspet\t2,452\t4,904 m3\t781,000.00 ISK\t29 km
Jaspet II-Grade\t1,029\t2,058 m3\t298,000.00 ISK\t28 km
Omber\t10,114\t6,068 m3\t1,110,000.00 ISK\t25 km
Omber\t23,066\t13,839 m3\t2,520,000.00 ISK\t29 km
Omber\t3,649\t2,189 m3\t399,000.00 ISK\t23 km
Omber II-Grade\t1,346\t807 m3\t132,000.00 ISK\t28 km
Blue Ice\t253\t253,000 m3\t44,100,000.00 ISK\t3,009 m
Not A Rock\t5\t5 m3\t1.00 ISK\t1 km
A header line with no tabs";

    #[test]
    fn numbers_in_any_format() {
        assert_eq!(number("1,192"), Some(1192.0));
        assert_eq!(number("1.192"), Some(1192.0));
        assert_eq!(number("1 192"), Some(1192.0));
        assert_eq!(number("379,000.00 ISK"), Some(379_000.0));
        assert_eq!(number("379.000,00 ISK"), Some(379_000.0));
        assert_eq!(number("2,384 m3"), Some(2384.0));
        assert_eq!(number("0,5"), Some(0.5));
        assert_eq!(number("ISK"), None);
        assert_eq!(distance("26 km"), Some(26_000.0));
        assert_eq!(distance("3,009 m"), Some(3009.0));
        assert_eq!(distance("0 m"), Some(0.0));
    }

    #[test]
    fn reads_a_survey_scan() {
        let d = data();
        let s = parse(&d, HOME_BELT);
        assert_eq!(s.lines, 9, "the line without tabs isn't a rock");
        assert_eq!(s.rocks.len(), 8);
        assert_eq!(s.unknown, vec!["Not A Rock\t5\t5 m3\t1.00 ISK\t1 km".to_string()]);
        let omber = &s.rocks[3];
        assert_eq!((d.name(omber.ore).as_str(), omber.units), ("Omber", 10_114));
        assert!((omber.m3 - 6068.4).abs() < 1e-6, "units × 0.6 m³: {}", omber.m3);
        assert_eq!((omber.isk, omber.distance), (1_110_000.0, 25_000.0));
        assert_eq!(s.rocks[7].distance, 3009.0);
    }

    #[test]
    fn clearing_the_home_belt() {
        let d = data();
        let lib: Vec<SavedFit> = [METEOR_GNASHER, PORPOISE, DARK_STAR, FROST_FIEND]
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let r = eft::read(&d, t).unwrap();
                SavedFit { id: i as u64 + 1, name: r.name, fit: r.fit, role: None }
            })
            .collect();
        let mut f = Fleet::new(1, "Home belt".into());
        for (k, fit) in [1u64, 1, 2, 3, 4].iter().enumerate() {
            let mut s = Ship::new(k as u64 + 1, PilotRef::AllV, k as i32, 0);
            s.fit = Some(*fit);
            f.ships.push(s);
        }
        let scan = parse(&d, HOME_BELT);
        let p = d.pilot_all(5);
        let r = clear(&d, &scan, &f, &lib, &|_| Some(p.clone()));
        assert_eq!(r.ores.len(), 5, "Omber, Blue Ice, Jaspet, Jaspet II-Grade, Omber II-Grade");
        assert_eq!(d.name(r.ores[0].ore), "Blue Ice", "biggest by m³ first");
        // the ice: only the Retriever mines it; on ore it can't
        let ice = &r.ores[0];
        assert_eq!(ice.cant, vec![0, 1, 2], "the Hulks and the Porpoise's ore drones can't mine ice");
        let omber = r.ores.iter().find(|o| d.name(o.ore) == "Omber").unwrap();
        assert!(omber.cant.contains(&4), "the Retriever can't mine Omber");
        // residue takes ore out faster; time = m³ ÷ (mined + wasted); crits don't count
        assert!(omber.wasted_h > 0.0);
        let t = omber.m3 / (omber.mined_h + omber.wasted_h);
        assert!((omber.hours.unwrap() - t).abs() < 1e-9);
        let total: f64 = r.ores.iter().filter_map(|o| o.hours).sum();
        assert!((r.hours - total).abs() < 1e-9 && !r.missing);
        // the Hulks load Coherent Type A I: ships start at I / A
        assert_eq!(omber.crystals[0], d.type_by_name("Coherent Asteroid Mining Crystal Type A I"));
        // holds: the Occator's fleet hangar and the Porpoise's fleet hangar and ore hold
        let holds: Vec<(usize, &str)> = r.storage.iter().map(|s| (s.0, s.1)).collect();
        assert_eq!(holds, [(2, "Fleet hangar"), (2, "Ore hold"), (3, "Fleet hangar")]);
        // the Porpoise compresses ore (not ice): ore ÷100
        assert_eq!(omber.compress, Some(0.01));
        assert_eq!(ice.compress, None, "a Porpoise has no ice compressor");
        let hauled = r.ores.iter().map(|o| o.m3 * o.compress.unwrap_or(1.0)).sum::<f64>();
        assert!((r.hauled_m3 - hauled).abs() < 1e-6);
        assert!(r.loads(r.m3).unwrap() >= r.loads(r.hauled_m3).unwrap());
    }
}
