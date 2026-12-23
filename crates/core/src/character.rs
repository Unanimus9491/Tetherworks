//! What a character is training and what they're worth, for the hub's character tiles: the skill
//! queue, wallet, and assets at EVE's average prices. Fetched after the main sync, so a problem
//! here never holds up blueprints, jobs or colonies. Plan: claude/character-tiles.md.

use crate::esi::{self, ESI_BASE, SCOPE_ASSETS, SCOPE_QUEUE, SCOPE_WALLET, esi_headers, now_unix, parse_time};
use crate::gamedata::{SkillType, atomic_write};
use crate::net::{self, EsiError};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// ESI's own refresh time for assets: asking sooner returns the same list.
const ASSETS_EVERY: i64 = 3600;
/// One price list covers every item; a day old is fine for an estimate.
const PRICES_EVERY: i64 = 24 * 3600;

/// One skill in the queue. A paused queue has no dates.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Queued {
    pub skill_id: u32,
    pub level: u8,
    #[serde(default)]
    pub start: Option<i64>,
    #[serde(default)]
    pub finish: Option<i64>,
    /// Skill points: where the level starts and ends, and where this training began.
    #[serde(default)]
    pub level_start_sp: f64,
    #[serde(default)]
    pub level_end_sp: f64,
    #[serde(default)]
    pub from_sp: f64,
}

/// Each part is None until it has synced (or without its permission).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CharInfo {
    #[serde(default)]
    pub queue: Option<Vec<Queued>>,
    #[serde(default)]
    pub wallet: Option<f64>,
    /// Everything they own except blueprints, at EVE's average prices.
    #[serde(default)]
    pub assets: Option<f64>,
    /// When `assets` was worked out.
    #[serde(default)]
    pub assets_at: i64,
}

/// What a character is training right now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Training {
    Skill {
        skill_id: u32,
        level: u8,
        /// How far through the level, 0 to 1.
        done: f32,
        /// Seconds left.
        left: i64,
    },
    /// The queue is empty, finished or paused.
    Nothing,
}

impl CharInfo {
    /// What's training at `now`, or None if the queue hasn't synced. The queue has every skill's
    /// dates, so this moves on to the next skill without another sync.
    pub fn training(&self, now: i64) -> Option<Training> {
        let queue = self.queue.as_ref()?;
        let current = queue.iter().filter_map(|q| Some((q, q.start?, q.finish?))).find(|&(_, start, finish)| start <= now && now < finish);
        Some(match current {
            Some((q, start, finish)) => {
                let time = (now - start) as f64 / (finish - start).max(1) as f64;
                let whole = q.level_end_sp - q.level_start_sp;
                // part-trained skills start part of the way along
                let done = if whole > 0.0 { (q.from_sp + (q.level_end_sp - q.from_sp) * time - q.level_start_sp) / whole } else { time };
                Training::Skill { skill_id: q.skill_id, level: q.level, done: done.clamp(0.0, 1.0) as f32, left: finish - now }
            }
            None => Training::Nothing,
        })
    }

    /// Wallet plus assets, once both have synced.
    pub fn net_worth(&self) -> Option<f64> {
        Some(self.wallet? + self.assets?)
    }
}

/// "Mining Barge V", with the skill's name from the game data.
pub fn skill_label(types: &[SkillType], skill_id: u32, level: u8) -> String {
    let name = types.iter().find(|t| t.id == skill_id).map_or("Unknown skill", |t| t.name.as_str());
    let level = ["0", "I", "II", "III", "IV", "V"].get(level as usize).copied().unwrap_or("");
    format!("{name} {level}")
}

/// ISK in short: 48.2B, 3.18B, 940M, 12.5K. Three figures, whatever the size.
pub fn isk(n: f64) -> String {
    let sign = if n < 0.0 { "-" } else { "" };
    let n = n.abs();
    let mut unit = 0;
    let mut v = n;
    const UNITS: [&str; 5] = ["", "K", "M", "B", "T"];
    // 999.5 would round up to 1000, so it moves to the next unit
    while v >= 999.5 && unit + 1 < UNITS.len() {
        v /= 1000.0;
        unit += 1;
    }
    let places = if unit == 0 || v >= 99.95 { 0 } else if v >= 9.995 { 1 } else { 2 };
    format!("{sign}{v:.places$}{}", UNITS[unit])
}

// ----------------------------------------------------------------------------- what ESI sends
#[derive(Deserialize)]
struct EsiQueued {
    skill_id: u32,
    finished_level: u8,
    #[serde(default)]
    queue_position: i64,
    #[serde(default)]
    start_date: Option<String>,
    #[serde(default)]
    finish_date: Option<String>,
    #[serde(default)]
    level_start_sp: f64,
    #[serde(default)]
    level_end_sp: f64,
    #[serde(default)]
    training_start_sp: Option<f64>,
}

#[derive(Deserialize)]
struct EsiAsset {
    type_id: u32,
    #[serde(default)]
    quantity: i64,
    #[serde(default)]
    is_blueprint_copy: Option<bool>,
}

#[derive(Deserialize)]
struct EsiPrice {
    type_id: u32,
    #[serde(default)]
    average_price: Option<f64>,
    #[serde(default)]
    adjusted_price: Option<f64>,
}

fn parse_queue(text: &str) -> Result<Vec<Queued>, String> {
    let mut q: Vec<EsiQueued> = serde_json::from_str(text).map_err(|e| format!("Unexpected skill queue data from ESI: {e}"))?;
    q.sort_by_key(|s| s.queue_position);
    Ok(q.into_iter()
        .map(|s| Queued {
            skill_id: s.skill_id,
            level: s.finished_level.min(5),
            start: s.start_date.as_deref().and_then(parse_time),
            finish: s.finish_date.as_deref().and_then(parse_time),
            level_start_sp: s.level_start_sp,
            level_end_sp: s.level_end_sp,
            from_sp: s.training_start_sp.unwrap_or(s.level_start_sp),
        })
        .collect())
}

fn parse_prices(text: &str) -> Result<HashMap<u32, f64>, String> {
    let p: Vec<EsiPrice> = serde_json::from_str(text).map_err(|e| format!("Unexpected price data from ESI: {e}"))?;
    Ok(p.into_iter().filter_map(|p| Some((p.type_id, p.average_price.or(p.adjusted_price)?))).collect())
}

/// Assets at `prices`. Blueprints are left out, originals and copies: most originals have no
/// market price, and a copy would be counted at the original's.
fn value(assets: &[EsiAsset], blueprints: &HashSet<u32>, prices: &HashMap<u32, f64>) -> f64 {
    assets
        .iter()
        .filter(|a| a.is_blueprint_copy.is_none() && !blueprints.contains(&a.type_id))
        .map(|a| prices.get(&a.type_id).copied().unwrap_or(0.0) * a.quantity.max(1) as f64)
        .sum()
}

// ----------------------------------------------------------------------------- fetching
/// One page's text, and how many pages there are.
fn get(url: &str, token: Option<&str>) -> Result<(String, u32), EsiError> {
    let bearer = token.map(|t| format!("Bearer {t}")).unwrap_or_default();
    let headers = esi_headers(&bearer);
    // public routes go without the login
    let headers = if token.is_some() { &headers[..] } else { &headers[1..] };
    let mut resp = net::esi_get(url, headers)?;
    let pages = resp.headers().get("x-pages").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).unwrap_or(1);
    let text = resp.body_mut().with_config().limit(50 * 1024 * 1024).read_to_string().map_err(|e| EsiError::Other(net::describe(&e, "EVE's API")))?;
    Ok((text, pages))
}

/// A character to look up, with the login the main sync just used.
pub struct Lookup {
    pub character_id: u64,
    pub token: String,
    pub scopes: Vec<String>,
    /// Blueprint types they own, left out of their assets.
    pub blueprints: HashSet<u32>,
}

#[derive(Default)]
pub struct Found {
    pub info: HashMap<u64, CharInfo>,
    /// Permissions EVE refused, by character.
    pub refused: Vec<(u64, &'static str)>,
}

/// Looks up every character. `known` is what's saved: anything that fails, or isn't due yet,
/// keeps its saved value. Stops early if ESI asks us to.
pub fn fetch(lookups: &[Lookup], known: &HashMap<u64, CharInfo>, dir: &Path) -> Found {
    let mut out = Found::default();
    let mut prices: Option<HashMap<u32, f64>> = None;
    'characters: for l in lookups {
        let mut info = known.get(&l.character_id).cloned().unwrap_or_default();
        let base = format!("{ESI_BASE}/characters/{}", l.character_id);
        for scope in [SCOPE_QUEUE, SCOPE_WALLET, SCOPE_ASSETS] {
            if !l.scopes.iter().any(|s| s == scope) {
                continue;
            }
            let result = match scope {
                SCOPE_QUEUE => get(&format!("{base}/skillqueue"), Some(&l.token)).and_then(|(t, _)| parse_queue(&t).map_err(EsiError::Other)).map(|q| info.queue = Some(q)),
                SCOPE_WALLET => get(&format!("{base}/wallet"), Some(&l.token))
                    .and_then(|(t, _)| t.trim().parse::<f64>().map_err(|e| EsiError::Other(e.to_string())))
                    .map(|w| info.wallet = Some(w)),
                _ if info.assets.is_some() && now_unix() - info.assets_at < ASSETS_EVERY => Ok(()),
                _ => (|| {
                    if prices.is_none() {
                        prices = Some(load_prices(dir)?);
                    }
                    let assets = fetch_assets(&base, &l.token)?;
                    info.assets = Some(value(&assets, &l.blueprints, prices.as_ref().unwrap_or(&HashMap::new())));
                    info.assets_at = now_unix();
                    Ok(())
                })(),
            };
            match result {
                Err(EsiError::Status(403)) => out.refused.push((l.character_id, scope)),
                Err(EsiError::Busy(_)) => {
                    out.info.insert(l.character_id, info);
                    break 'characters;
                }
                _ => {}
            }
        }
        out.info.insert(l.character_id, info);
    }
    out
}

fn fetch_assets(base: &str, token: &str) -> Result<Vec<EsiAsset>, EsiError> {
    let (mut all, mut page) = (Vec::new(), 1);
    loop {
        let (text, pages) = get(&format!("{base}/assets?page={page}"), Some(token))?;
        let mut batch: Vec<EsiAsset> = serde_json::from_str(&text).map_err(|e| EsiError::Other(format!("Unexpected asset data from ESI: {e}")))?;
        all.append(&mut batch);
        if page >= pages {
            return Ok(all);
        }
        page += 1;
    }
}

#[derive(Default, Serialize, Deserialize)]
struct PriceList {
    at: i64,
    prices: HashMap<u32, f64>,
}

/// EVE's average prices: saved for a day, and an older list is used if a new one can't be had.
fn load_prices(dir: &Path) -> Result<HashMap<u32, f64>, EsiError> {
    let path = dir.join("market_prices.json");
    let saved: Option<PriceList> = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(|p: &PriceList| !p.prices.is_empty());
    if let Some(p) = &saved
        && now_unix() - p.at < PRICES_EVERY
    {
        return Ok(saved.unwrap_or_default().prices);
    }
    let fresh = get(&format!("{ESI_BASE}/markets/prices"), None).and_then(|(t, _)| parse_prices(&t).map_err(EsiError::Other));
    match (fresh, saved) {
        (Ok(prices), _) if !prices.is_empty() => {
            let list = PriceList { at: now_unix(), prices };
            if let Ok(json) = serde_json::to_vec(&list) {
                let _ = atomic_write(&path, &json);
            }
            Ok(list.prices)
        }
        (_, Some(p)) => Ok(p.prices),
        (Err(e), None) => Err(e),
        (Ok(_), None) => Err(EsiError::Other("EVE's price list came back empty".into())),
    }
}

// ----------------------------------------------------------------------------- saved
pub fn info_path(dir: &Path) -> PathBuf {
    dir.join("characters.json")
}

/// From the last sync (a cache, like skills).
pub fn load(path: &Path) -> HashMap<u64, CharInfo> {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save(path: &Path, info: &HashMap<u64, CharInfo>) {
    if let Ok(json) = serde_json::to_vec(info) {
        let _ = atomic_write(path, &json);
    }
}

/// "2d 14h" left of the skill in training.
pub fn time_left(secs: i64) -> String {
    esi::format_remaining(secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUEUE: &str = r#"[
        {"skill_id":3386,"finished_level":4,"queue_position":1,"start_date":"2026-12-23T12:00:00Z","finish_date":"2026-12-24T12:00:00Z","level_start_sp":1000,"level_end_sp":2000,"training_start_sp":1000},
        {"skill_id":17940,"finished_level":5,"queue_position":0,"start_date":"2026-12-23T10:00:00Z","finish_date":"2026-12-23T12:00:00Z","level_start_sp":1000,"level_end_sp":2000,"training_start_sp":1500}
    ]"#;

    #[test]
    fn the_queue_moves_on_by_itself() {
        let info = CharInfo { queue: Some(parse_queue(QUEUE).unwrap()), ..Default::default() };
        let at = |t: &str| info.training(parse_time(t).unwrap()).unwrap();
        // half trained before it started, and half way through the rest
        assert_eq!(at("2026-12-23T11:00:00Z"), Training::Skill { skill_id: 17940, level: 5, done: 0.75, left: 3600 });
        // the next skill, without another sync
        assert_eq!(at("2026-12-23T18:00:00Z"), Training::Skill { skill_id: 3386, level: 4, done: 0.25, left: 18 * 3600 });
        assert_eq!(at("2026-12-25T00:00:00Z"), Training::Nothing, "finished");
    }

    #[test]
    fn paused_empty_and_unknown_queues() {
        let paused = parse_queue(r#"[{"skill_id":3386,"finished_level":4,"queue_position":0}]"#).unwrap();
        assert_eq!(CharInfo { queue: Some(paused), ..Default::default() }.training(0), Some(Training::Nothing));
        assert_eq!(CharInfo { queue: Some(Vec::new()), ..Default::default() }.training(0), Some(Training::Nothing));
        assert_eq!(CharInfo::default().training(0), None, "not synced isn't the same as not training");
        assert!(parse_queue("{}").is_err());
    }

    #[test]
    fn assets_leave_blueprints_out() {
        let prices = parse_prices(r#"[{"type_id":34,"average_price":5.0,"adjusted_price":4.0},{"type_id":35,"adjusted_price":10.0},{"type_id":691,"average_price":1000000.0},{"type_id":692,"average_price":9.0},{"type_id":9}]"#).unwrap();
        let assets: Vec<EsiAsset> = serde_json::from_str(
            r#"[{"type_id":34,"quantity":100,"is_singleton":false,"item_id":1},{"type_id":35,"quantity":1,"is_singleton":true,"item_id":2},
                {"type_id":691,"quantity":1,"is_singleton":true,"item_id":3},{"type_id":692,"quantity":1,"is_blueprint_copy":true,"item_id":4},{"type_id":777,"quantity":5,"item_id":5}]"#,
        )
        .unwrap();
        // 100 × 5, plus 10 (no average, so the adjusted price); the original, the copy and the unpriced item add nothing
        assert_eq!(value(&assets, &HashSet::from([691]), &prices), 510.0);
        let info = CharInfo { wallet: Some(90.0), assets: Some(510.0), ..Default::default() };
        assert_eq!(info.net_worth(), Some(600.0));
        assert_eq!(CharInfo { wallet: Some(90.0), ..Default::default() }.net_worth(), None);
    }

    #[test]
    fn isk_in_three_figures() {
        for (n, s) in [(0.0, "0"), (950.0, "950"), (12_500.0, "12.5K"), (940e6, "940M"), (3.184e9, "3.18B"), (48.24e9, "48.2B"), (999_999_999.0, "1.00B"), (1.5e12, "1.50T"), (-2.5e6, "-2.50M")] {
            assert_eq!(isk(n), s);
        }
    }

    #[test]
    fn skill_names() {
        let types = vec![SkillType { id: 17940, name: "Mining Barge".into() }];
        assert_eq!(skill_label(&types, 17940, 5), "Mining Barge V");
        assert_eq!(skill_label(&types, 1, 3), "Unknown skill III");
    }

    #[test]
    fn saved_and_read_back() {
        let dir = std::env::temp_dir().join(format!("tetherworks-chars-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let info = HashMap::from([(7, CharInfo { queue: Some(parse_queue(QUEUE).unwrap()), wallet: Some(1.5), assets: None, assets_at: 0 })]);
        save(&info_path(&dir), &info);
        assert_eq!(load(&info_path(&dir)), info);
        // a day's prices are used without asking ESI
        let list = PriceList { at: now_unix(), prices: HashMap::from([(34, 5.0)]) };
        std::fs::write(dir.join("market_prices.json"), serde_json::to_vec(&list).unwrap()).unwrap();
        assert_eq!(load_prices(&dir).unwrap()[&34], 5.0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
