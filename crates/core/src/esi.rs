//! EVE Online login (SSO with PKCE, so no secret is needed) and blueprint sync via ESI.
//!
//! Characters and their refresh tokens are stored in `accounts.json` in the data folder.

use crate::gamedata::{USER_AGENT, atomic_write};
use crate::net::{self, EsiError};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const CLIENT_ID: &str = "397ffb1171354fa6a686dd5c37603d5d";
pub const CALLBACK_PORT: u16 = 51791;
pub const REDIRECT_URI: &str = "http://localhost:51791/callback";
pub const SCOPE_JOBS: &str = "esi-industry.read_character_jobs.v1";
/// Character skills, shared by every tool (e.g. PI command centers, later job times and yields).
pub const SCOPE_SKILLS: &str = "esi-skills.read_skills.v1";
/// Planetary Interaction colonies (the PI tool's Colonies view). Asked for together with skills,
/// so characters only log in again once.
pub const SCOPE_PLANETS: &str = "esi-planets.manage_planets.v1";
/// The active clone's implants (the Fleet Planner's mining bonuses).
pub const SCOPE_IMPLANTS: &str = "esi-clones.read_implants.v1";
/// The skill in training (hub character tiles).
pub const SCOPE_QUEUE: &str = "esi-skills.read_skillqueue.v1";
/// Wallet balance and assets: net worth on the hub's character tiles.
pub const SCOPE_WALLET: &str = "esi-wallet.read_character_wallet.v1";
pub const SCOPE_ASSETS: &str = "esi-assets.read_assets.v1";
pub const SCOPES: &str = "esi-characters.read_blueprints.v1 esi-industry.read_character_jobs.v1 esi-skills.read_skills.v1 esi-planets.manage_planets.v1 \
    esi-clones.read_implants.v1 esi-skills.read_skillqueue.v1 esi-wallet.read_character_wallet.v1 esi-assets.read_assets.v1";
const AUTHORIZE_URL: &str = "https://login.eveonline.com/v2/oauth/authorize/";
const TOKEN_URL: &str = "https://login.eveonline.com/v2/oauth/token";
pub(crate) const ESI_BASE: &str = "https://esi.evetech.net";
/// ESI behaviour version this code was written against.
const COMPATIBILITY_DATE: &str = "2025-09-30";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);

// ----------------------------------------------------------------------------- accounts
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Account {
    pub character_id: u64,
    pub name: String,
    pub refresh_token: String,
    /// Set when the token stops working and the character needs to log in again.
    #[serde(default)]
    pub needs_login: bool,
    /// Permissions asked for since this character logged in (scope names), found at login and at
    /// each sync. The hub flags the character "Outdated scope" until it logs in again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_scopes: Vec<String>,
}

/// Permissions added after the first release: a character whose login predates them still syncs
/// its blueprints, but needs to log in again for what these unlock.
pub const NEWER_SCOPES: [&str; 7] = [SCOPE_JOBS, SCOPE_SKILLS, SCOPE_PLANETS, SCOPE_IMPLANTS, SCOPE_QUEUE, SCOPE_WALLET, SCOPE_ASSETS];

/// Which of the newer permissions a login didn't grant.
pub fn missing_scopes(granted: &[String]) -> Vec<String> {
    NEWER_SCOPES.iter().filter(|s| !granted.iter().any(|g| g == *s)).map(|s| s.to_string()).collect()
}

/// What a permission is called on screen, and the tool that needs it.
pub fn scope_use(scope: &str) -> (&'static str, &'static str) {
    match scope {
        SCOPE_JOBS => ("Read industry jobs", "Collection & Industry Planner \u{b7} jobs"),
        SCOPE_SKILLS => ("Read skills", "Planetary Interaction \u{b7} skill check"),
        SCOPE_PLANETS => ("Read colonies", "Planetary Interaction \u{b7} colonies"),
        SCOPE_IMPLANTS => ("Read implants", "Fleet Planner \u{b7} implants"),
        SCOPE_QUEUE => ("Read skill queue", "Hub \u{b7} skill in training"),
        SCOPE_WALLET => ("Read wallet", "Hub \u{b7} net worth"),
        SCOPE_ASSETS => ("Read assets", "Hub \u{b7} net worth"),
        _ => ("Other permission", "Tetherworks"),
    }
}

pub fn load_accounts(path: &Path) -> Vec<Account> {
    crate::gamedata::load_or_set_aside(path).unwrap_or_default()
}

pub fn save_accounts(path: &Path, accounts: &[Account]) {
    if let Ok(json) = serde_json::to_vec_pretty(accounts) {
        let _ = atomic_write(path, &json);
    }
}

// ----------------------------------------------------------------------------- helpers
fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn url_decode(s: &str) -> String {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                (Some(h), Some(l)) => {
                    out.push(h * 16 + l);
                    i += 2;
                }
                _ => out.push(b'%'),
            },
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn random_token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    // Falls back to a time-based value only if the OS RNG is unavailable (practically never).
    if getrandom::fill(&mut buf).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        for (i, b) in buf.iter_mut().enumerate() {
            *b = (t.as_nanos() >> (i % 16 * 8)) as u8 ^ i as u8;
        }
    }
    URL_SAFE_NO_PAD.encode(buf)
}

fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

pub fn authorize_url(state: &str, challenge: &str) -> String {
    format!(
        "{AUTHORIZE_URL}?response_type=code&redirect_uri={}&client_id={CLIENT_ID}&scope={}&code_challenge={challenge}&code_challenge_method=S256&state={state}",
        url_encode(REDIRECT_URI),
        url_encode(SCOPES),
    )
}

pub fn open_in_browser(url: &str) {
    #[cfg(windows)]
    let _ = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: String,
}

/// Character ID and name from the access token (a JWT). ESI checks the signature itself
/// whenever the token is used, so it's only read here, not verified.
/// Scopes granted to an access token (the JWT `scp` claim: a string or a list).
fn scopes_from_jwt(token: &str) -> Vec<String> {
    let Some(payload) = token.split('.').nth(1) else { return Vec::new() };
    let Ok(bytes) = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')) else { return Vec::new() };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return Vec::new() };
    match v.get("scp") {
        Some(serde_json::Value::String(s)) => vec![s.clone()],
        Some(serde_json::Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    }
}

fn character_from_jwt(token: &str) -> Result<(u64, String), String> {
    let payload = token.split('.').nth(1).ok_or("Unexpected token format")?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .map_err(|e| format!("Unexpected token format: {e}"))?;
    #[derive(Deserialize)]
    struct Claims {
        sub: String,
        name: String,
    }
    let c: Claims = serde_json::from_slice(&bytes).map_err(|e| format!("Unexpected token contents: {e}"))?;
    let id = c
        .sub
        .rsplit(':')
        .next()
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| format!("Unexpected character id in token: {}", c.sub))?;
    Ok((id, c.name))
}

fn token_request(form: &[(&str, &str)]) -> Result<TokenResponse, TokenError> {
    let body: String = form.iter().map(|(k, v)| format!("{k}={}", url_encode(v))).collect::<Vec<_>>().join("&");
    let mut resp = net::api()
        .post(TOKEN_URL)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Host", "login.eveonline.com")
        .header("User-Agent", USER_AGENT)
        .send(body.as_str())
        .map_err(|e| match e {
            ureq::Error::StatusCode(400 | 401 | 403) => TokenError::Rejected,
            e => TokenError::Other(net::describe(&e, "EVE's login server")),
        })?;
    let text = resp.body_mut().read_to_string().map_err(|e| TokenError::Other(e.to_string()))?;
    serde_json::from_str(&text).map_err(|e| TokenError::Other(format!("Unexpected login response: {e}")))
}

enum TokenError {
    /// The refresh token was revoked or expired: the character must log in again.
    Rejected,
    Other(String),
}

// ----------------------------------------------------------------------------- login flow
#[derive(Default)]
pub struct LoginState {
    pub url: String,
    pub result: Option<Result<Account, String>>,
}

pub struct Login {
    pub state: Arc<Mutex<LoginState>>,
    pub cancel: Arc<AtomicBool>,
}

/// Starts a login: listens on localhost for EVE's redirect, opens the browser, and swaps
/// the returned code for tokens. Poll `state` for the result.
pub fn start_login(ctx: eframe::egui::Context) -> Login {
    let verifier = random_token(32);
    let challenge = pkce_challenge(&verifier);
    let csrf = random_token(16);
    let url = authorize_url(&csrf, &challenge);
    let state = Arc::new(Mutex::new(LoginState { url: url.clone(), result: None }));
    let cancel = Arc::new(AtomicBool::new(false));
    let (st, cn) = (state.clone(), cancel.clone());
    std::thread::spawn(move || {
        let result = run_login(&url, &csrf, &verifier, &cn);
        if !cn.load(Ordering::SeqCst) {
            if let Ok(mut g) = st.lock() {
                g.result = Some(result);
            }
            ctx.request_repaint();
        }
    });
    Login { state, cancel }
}

fn run_login(url: &str, csrf: &str, verifier: &str, cancel: &AtomicBool) -> Result<Account, String> {
    // Browsers may resolve "localhost" to IPv4 or IPv6, so listen on both where possible.
    let mut listeners = Vec::new();
    for addr in [format!("127.0.0.1:{CALLBACK_PORT}"), format!("[::1]:{CALLBACK_PORT}")] {
        if let Ok(l) = TcpListener::bind(&addr) {
            let _ = l.set_nonblocking(true);
            listeners.push(l);
        }
    }
    if listeners.is_empty() {
        return Err(format!(
            "Couldn't listen on port {CALLBACK_PORT} for the login result. Is another copy of Tetherworks open?"
        ));
    }
    open_in_browser(url);

    let started = Instant::now();
    let code = loop {
        if cancel.load(Ordering::SeqCst) {
            return Err("Cancelled".into());
        }
        if started.elapsed() > LOGIN_TIMEOUT {
            return Err("Timed out waiting for the EVE login. Please try again.".into());
        }
        let mut got = None;
        for l in &listeners {
            if let Ok((stream, _)) = l.accept() {
                got = handle_callback(stream, csrf);
                if got.is_some() {
                    break;
                }
            }
        }
        match got {
            Some(Ok(code)) => break code,
            Some(Err(e)) => return Err(e),
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    };

    let tokens = token_request(&[
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("client_id", CLIENT_ID),
        ("code_verifier", verifier),
    ])
    .map_err(|e| match e {
        TokenError::Rejected => "EVE rejected the login code. Please try again.".to_string(),
        TokenError::Other(m) => m,
    })?;
    let (character_id, name) = character_from_jwt(&tokens.access_token)?;
    let missing = missing_scopes(&scopes_from_jwt(&tokens.access_token));
    Ok(Account { character_id, name, refresh_token: tokens.refresh_token, needs_login: false, missing_scopes: missing })
}

/// Reads one HTTP request. Returns None for requests that aren't the login callback (e.g. favicon).
fn handle_callback(mut stream: TcpStream, csrf: &str) -> Option<Result<String, String>> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = [0u8; 8192];
    let n = stream.read(&mut buf).ok()?;
    let req = String::from_utf8_lossy(&buf[..n]);
    let path = req.lines().next()?.split_whitespace().nth(1)?.to_string();
    if !path.starts_with("/callback") {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return None;
    }
    let query = path.split_once('?').map(|(_, q)| q).unwrap_or("");
    let params: HashMap<String, String> = query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.to_string(), url_decode(v)))
        .collect();
    let result = if params.get("state").map(String::as_str) != Some(csrf) {
        Err("The login response didn't match this request. Please try again.".to_string())
    } else if let Some(code) = params.get("code") {
        Ok(code.clone())
    } else {
        Err(params
            .get("error_description")
            .or_else(|| params.get("error"))
            .cloned()
            .unwrap_or_else(|| "Login was cancelled.".into()))
    };
    let (title, msg) = match &result {
        Ok(_) => ("Logged in", "You can close this tab and go back to Tetherworks."),
        Err(_) => ("Login failed", "Go back to Tetherworks for details."),
    };
    let html = format!(
        "<!DOCTYPE html><html><head><meta charset=utf-8><title>Tetherworks</title></head>\
         <body style=\"margin:0;height:100vh;display:flex;align-items:center;justify-content:center;\
         background:#181615;color:#ece6dc;font-family:Segoe UI,Inter,sans-serif\">\
         <div style=\"background:#232120;border:1px solid #34302d;border-radius:12px;padding:32px 40px;text-align:center\">\
         <div style=\"color:#FFAE00;font-size:22px;font-weight:700;margin-bottom:8px\">{title}</div>\
         <div style=\"color:#9a928a\">{msg}</div></div></body></html>"
    );
    let _ = stream.write_all(
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
            html.len()
        )
        .as_bytes(),
    );
    Some(result)
}

// ----------------------------------------------------------------------------- blueprint sync
#[derive(Deserialize, Debug, Clone)]
pub struct EsiBlueprint {
    #[serde(default)]
    pub item_id: u64,
    pub type_id: u32,
    /// -1: a single original, -2: a copy, positive: a stack of originals.
    pub quantity: i64,
    pub material_efficiency: i64,
    pub time_efficiency: i64,
    /// Runs left on a copy; -1 for originals.
    #[serde(default = "minus_one")]
    pub runs: i64,
}

fn minus_one() -> i64 {
    -1
}

/// Per blueprint type: how many originals, and the best ME/TE among them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Owned {
    pub qty: u32,
    pub me: u8,
    pub te: u8,
}

/// One line of the duplicate breakdown: originals a character holds at a given ME/TE.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncedOriginal {
    pub character: String,
    pub me: u8,
    pub te: u8,
    pub count: u32,
}

/// Blueprint copies a character holds at a given ME/TE and runs left. Kept for tools that plan
/// with copies (the collection itself counts originals only).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncedCopy {
    pub character: String,
    pub me: u8,
    pub te: u8,
    pub runs: u32,
    pub count: u32,
}

/// Adds one character's blueprint copies, grouped by ME/TE/runs, best first.
pub fn summarise_copies(character: &str, bps: &[EsiBlueprint], copies: &mut HashMap<u32, Vec<SyncedCopy>>) {
    for bp in bps.iter().filter(|b| b.quantity == -2) {
        let me = bp.material_efficiency.clamp(0, 10) as u8;
        let te = bp.time_efficiency.clamp(0, 20) as u8;
        let runs = bp.runs.max(0) as u32;
        let list = copies.entry(bp.type_id).or_default();
        match list.iter_mut().find(|c| c.character == character && c.me == me && c.te == te && c.runs == runs) {
            Some(c) => c.count += 1,
            None => list.push(SyncedCopy { character: character.to_string(), me, te, runs, count: 1 }),
        }
    }
    for list in copies.values_mut() {
        list.sort_by(|a, b| (b.me, b.te, b.runs).cmp(&(a.me, a.te, a.runs)).then_with(|| a.character.cmp(&b.character)));
    }
}

/// Adds one character's blueprints. Cards show the total count and the best ME/TE;
/// `details` keeps every distinct original for the side panel.
pub fn summarise(
    character: &str,
    bps: &[EsiBlueprint],
    into: &mut HashMap<u32, Owned>,
    details: &mut HashMap<u32, Vec<SyncedOriginal>>,
) {
    for bp in bps {
        let count = match bp.quantity {
            -1 => 1,
            q if q > 0 => q as u32,
            _ => continue, // copies don't count
        };
        let me = bp.material_efficiency.clamp(0, 10) as u8;
        let te = bp.time_efficiency.clamp(0, 20) as u8;
        let o = into.entry(bp.type_id).or_default();
        o.qty += count;
        o.me = o.me.max(me);
        o.te = o.te.max(te);
        let list = details.entry(bp.type_id).or_default();
        match list.iter_mut().find(|d| d.character == character && d.me == me && d.te == te) {
            Some(d) => d.count += count,
            None => list.push(SyncedOriginal { character: character.to_string(), me, te, count }),
        }
    }
    for list in details.values_mut() {
        // best researched first
        list.sort_by(|a, b| (b.me, b.te).cmp(&(a.me, a.te)).then_with(|| a.character.cmp(&b.character)));
    }
}

/// The headers every ESI request sends.
pub(crate) fn esi_headers(bearer: &str) -> [(&'static str, &str); 4] {
    [("Authorization", bearer), ("X-Compatibility-Date", COMPATIBILITY_DATE), ("User-Agent", USER_AGENT), ("Accept", "application/json")]
}

fn fetch_blueprints(character_id: u64, access_token: &str) -> Result<Vec<EsiBlueprint>, EsiError> {
    let bearer = format!("Bearer {access_token}");
    let mut all = Vec::new();
    let mut page = 1;
    loop {
        let url = format!("{ESI_BASE}/characters/{character_id}/blueprints?page={page}");
        let mut resp = net::esi_get(&url, &esi_headers(&bearer))?;
        let pages: u32 = resp
            .headers()
            .get("x-pages")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok())
            .unwrap_or(1);
        let text = resp
            .body_mut()
            .with_config()
            .limit(50 * 1024 * 1024)
            .read_to_string()
            .map_err(|e| EsiError::Other(net::describe(&e, "EVE's API")))?;
        let mut batch: Vec<EsiBlueprint> =
            serde_json::from_str(&text).map_err(|e| EsiError::Other(format!("Unexpected blueprint data from ESI: {e}")))?;
        all.append(&mut batch);
        if page >= pages {
            break;
        }
        page += 1;
    }
    Ok(all)
}

// ----------------------------------------------------------------------------- industry jobs
#[derive(Deserialize, Debug, Clone)]
struct EsiJob {
    activity_id: u32,
    blueprint_id: u64,
    blueprint_type_id: u32,
    #[serde(default)]
    runs: u32,
    start_date: String,
    end_date: String,
    status: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Activity {
    MeResearch,
    TeResearch,
    Copying,
    Manufacturing,
    Reaction,
}

impl Activity {
    fn from_id(id: u32) -> Option<Self> {
        Some(match id {
            1 => Activity::Manufacturing,
            3 => Activity::TeResearch,
            4 => Activity::MeResearch,
            5 => Activity::Copying,
            9 | 11 => Activity::Reaction,
            _ => return None, // invention etc. use copies, not originals
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Activity::MeResearch => "ME research",
            Activity::TeResearch => "TE research",
            Activity::Copying => "Copying",
            Activity::Manufacturing => "Manufacturing",
            Activity::Reaction => "Reaction",
        }
    }

    /// Research and copying can only be done on originals.
    fn needs_original(self) -> bool {
        matches!(self, Activity::MeResearch | Activity::TeResearch | Activity::Copying)
    }
}

/// An industry job using one of your blueprints.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub character: String,
    pub type_id: u32,
    pub activity: Activity,
    /// Levels being researched, or runs.
    pub runs: u32,
    /// ME/TE level of that blueprint when the job started, if known.
    pub from_level: Option<u8>,
    pub start: i64,
    pub end: i64,
    /// "active", "paused" or "ready" (EVE's status; "active" past its end is shown as ready).
    pub status: String,
}

impl Job {
    pub fn is_ready(&self, now: i64) -> bool {
        self.status == "ready" || (self.status == "active" && now >= self.end)
    }
    pub fn is_running(&self, now: i64) -> bool {
        self.status == "active" && now < self.end
    }
    pub fn progress(&self, now: i64) -> f32 {
        if self.end <= self.start {
            return 1.0;
        }
        ((now - self.start) as f32 / (self.end - self.start) as f32).clamp(0.0, 1.0)
    }
    /// Level the blueprint reaches when a research job finishes.
    pub fn to_level(&self) -> Option<u8> {
        let max = if self.activity == Activity::TeResearch { 20 } else { 10 };
        let step = if self.activity == Activity::TeResearch { 2 } else { 1 };
        let runs = self.runs.min(20) as u8;
        self.from_level.map(|f| (f + runs * step).min(max))
    }
}

pub fn now_unix() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Parses ESI timestamps like "2026-11-26T10:15:00Z" to unix seconds.
pub fn parse_time(s: &str) -> Option<i64> {
    let s = s.trim().trim_end_matches('Z');
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.split(':');
    let h: i64 = t.next()?.parse().ok()?;
    let mi: i64 = t.next()?.parse().ok()?;
    let sec: f64 = t.next().unwrap_or("0").parse().ok()?;
    // days from civil (Howard Hinnant's algorithm)
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + h * 3600 + mi * 60 + sec as i64)
}

/// "2d 3h", "4h 12m", "9m", "<1m"
pub fn format_remaining(secs: i64) -> String {
    let secs = secs.max(0);
    let (d, h, m) = (secs / 86400, (secs % 86400) / 3600, (secs % 3600) / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        "<1m".into()
    }
}

fn fetch_jobs(character_id: u64, access_token: &str) -> Result<Vec<EsiJob>, EsiError> {
    let url = format!("{ESI_BASE}/characters/{character_id}/industry/jobs");
    let bearer = format!("Bearer {access_token}");
    let mut resp = net::esi_get(&url, &esi_headers(&bearer))?;
    let text = resp.body_mut().read_to_string().map_err(|e| EsiError::Other(net::describe(&e, "EVE's API")))?;
    serde_json::from_str(&text).map_err(|e| EsiError::Other(format!("Unexpected industry job data from ESI: {e}")))
}

/// Turns ESI jobs into Tetherworks jobs, filling in the starting ME/TE from the blueprint list.
fn convert_jobs(character: &str, jobs: &[EsiJob], bps: &[EsiBlueprint]) -> Vec<Job> {
    let levels: HashMap<u64, (u8, u8)> = bps
        .iter()
        .map(|b| (b.item_id, (b.material_efficiency.clamp(0, 10) as u8, b.time_efficiency.clamp(0, 20) as u8)))
        .collect();
    jobs.iter()
        .filter(|j| matches!(j.status.as_str(), "active" | "paused" | "ready"))
        .filter_map(|j| {
            let activity = Activity::from_id(j.activity_id)?;
            let from_level = levels.get(&j.blueprint_id).map(|(me, te)| match activity {
                Activity::TeResearch => *te,
                _ => *me,
            });
            Some(Job {
                character: character.to_string(),
                type_id: j.blueprint_type_id,
                activity,
                runs: j.runs,
                from_level,
                start: parse_time(&j.start_date)?,
                end: parse_time(&j.end_date)?,
                status: j.status.clone(),
            })
        })
        .collect()
}

pub fn jobs_path(dir: &Path) -> PathBuf {
    dir.join("jobs.json")
}

pub fn load_jobs(path: &Path) -> Vec<Job> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_jobs(path: &Path, jobs: &[Job]) {
    if let Ok(json) = serde_json::to_vec(jobs) {
        let _ = atomic_write(path, &json);
    }
}

#[derive(Default)]
pub struct SyncResult {
    pub owned: HashMap<u32, Owned>,
    pub details: HashMap<u32, Vec<SyncedOriginal>>,
    /// Blueprint copies, by blueprint type.
    pub copies: HashMap<u32, Vec<SyncedCopy>>,
    /// Characters that synced successfully.
    pub synced: Vec<String>,
    /// Problems, per character.
    pub errors: Vec<String>,
    /// ESI asked us to stop for this many seconds, so the sync ended early.
    pub busy: Option<u64>,
    /// Accounts with refreshed tokens / login flags, to save back.
    pub accounts: Vec<Account>,
    pub jobs: Vec<Job>,
    /// Blueprint types tied up in research/copy jobs but missing from the blueprint list:
    /// they're still owned, so a sync mustn't mark them missing.
    pub in_jobs_unlisted: Vec<u32>,
    /// Characters whose login predates job tracking (need to log in again for it).
    pub without_job_scope: Vec<String>,
    /// Skills of every character that synced, by character ID.
    pub skills: HashMap<u64, CharSkills>,
    /// Characters whose login predates skills and PI (need to log in again for them).
    pub without_new_scopes: Vec<String>,
    /// PI colonies of every character that synced them, by character ID.
    pub colonies: HashMap<u64, Vec<crate::colonies::Colony>>,
    /// Active-clone implants of every character with the implants permission, by character ID.
    pub implants: HashMap<u64, Vec<u32>>,
    /// Skill queue, wallet and assets, by character ID.
    pub info: HashMap<u64, crate::character::CharInfo>,
}

/// One character's skills: the level usable right now for each skill they have (an Alpha clone's
/// active level can be lower than what's trained), plus total skill points.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CharSkills {
    pub levels: std::collections::BTreeMap<u32, u8>,
    #[serde(default)]
    pub total_sp: u64,
}

#[derive(Deserialize)]
struct EsiSkills {
    #[serde(default)]
    skills: Vec<EsiSkill>,
    #[serde(default)]
    total_sp: u64,
}
#[derive(Deserialize)]
struct EsiSkill {
    skill_id: u32,
    active_skill_level: u8,
}

fn parse_skills(text: &str) -> Result<CharSkills, String> {
    let s: EsiSkills = serde_json::from_str(text).map_err(|e| format!("Unexpected skill data from ESI: {e}"))?;
    Ok(CharSkills { levels: s.skills.into_iter().map(|k| (k.skill_id, k.active_skill_level.min(5))).collect(), total_sp: s.total_sp })
}

fn fetch_skills(character_id: u64, access_token: &str) -> Result<CharSkills, EsiError> {
    let url = format!("{ESI_BASE}/characters/{character_id}/skills");
    let bearer = format!("Bearer {access_token}");
    let mut resp = net::esi_get(&url, &esi_headers(&bearer))?;
    let text = resp.body_mut().read_to_string().map_err(|e| EsiError::Other(net::describe(&e, "EVE's API")))?;
    parse_skills(&text).map_err(EsiError::Other)
}

/// The active clone's implants (type IDs).
fn fetch_implants(character_id: u64, access_token: &str) -> Result<Vec<u32>, EsiError> {
    let url = format!("{ESI_BASE}/characters/{character_id}/implants");
    let bearer = format!("Bearer {access_token}");
    let mut resp = net::esi_get(&url, &esi_headers(&bearer))?;
    let text = resp.body_mut().read_to_string().map_err(|e| EsiError::Other(net::describe(&e, "EVE's API")))?;
    parse_implants(&text).map_err(EsiError::Other)
}

fn parse_implants(text: &str) -> Result<Vec<u32>, String> {
    serde_json::from_str(text).map_err(|e| format!("implants: {e}"))
}

pub fn implants_path(dir: &Path) -> PathBuf {
    dir.join("implants.json")
}

/// Implants from the last sync, by character ID (a cache, like skills).
pub fn load_implants(path: &Path) -> HashMap<u64, Vec<u32>> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_implants(path: &Path, implants: &HashMap<u64, Vec<u32>>) {
    if let Ok(json) = serde_json::to_vec(implants) {
        let _ = atomic_write(path, &json);
    }
}

pub fn skills_path(dir: &Path) -> PathBuf {
    dir.join("skills.json")
}

/// Skills from the last sync (a cache: a sync rebuilds it, so no set-aside needed).
pub fn load_skills(path: &Path) -> HashMap<u64, CharSkills> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_skills(path: &Path, skills: &HashMap<u64, CharSkills>) {
    if let Ok(json) = serde_json::to_vec(skills) {
        let _ = atomic_write(path, &json);
    }
}

pub struct Sync {
    pub result: Arc<Mutex<Option<SyncResult>>>,
}

/// `planet_names`: planet names already known (from saved colonies), so only new ones are looked up.
/// `known`: each character's saved skill queue and worth, for what isn't due or can't be fetched.
/// `dir`: the data folder (EVE's price list is saved there).
pub fn start_sync(accounts: Vec<Account>, mut planet_names: HashMap<u64, String>, known: HashMap<u64, crate::character::CharInfo>, dir: PathBuf, ctx: eframe::egui::Context) -> Sync {
    let result = Arc::new(Mutex::new(None));
    let r = result.clone();
    std::thread::spawn(move || {
        let mut out = SyncResult::default();
        // ESI asked us to stop (rate limit or error allowance): one message, no more requests.
        // Characters not reached keep their saved data; nothing is applied unless all synced.
        let mut busy: Option<u64> = net::esi_paused_for();
        let mut lookups = Vec::new();
        for mut acc in accounts {
            if busy.is_some() {
                break;
            }
            if acc.needs_login {
                out.errors.push(format!("{}: needs to log in again", acc.name));
                out.accounts.push(acc);
                continue;
            }
            let tokens = token_request(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", &acc.refresh_token),
                ("client_id", CLIENT_ID),
            ]);
            match tokens {
                Ok(t) => {
                    acc.refresh_token = t.refresh_token; // EVE rotates refresh tokens
                    let scopes = scopes_from_jwt(&t.access_token);
                    acc.missing_scopes = missing_scopes(&scopes);
                    match fetch_blueprints(acc.character_id, &t.access_token) {
                        Ok(bps) => {
                            let jobs = if scopes.iter().any(|s| s == SCOPE_JOBS) {
                                match fetch_jobs(acc.character_id, &t.access_token) {
                                    Ok(j) => Some(convert_jobs(&acc.name, &j, &bps)),
                                    Err(EsiError::Status(403)) => {
                                        out.without_job_scope.push(acc.name.clone());
                                        add_missing(&mut acc.missing_scopes, SCOPE_JOBS);
                                        Some(Vec::new())
                                    }
                                    Err(EsiError::Busy(secs)) => {
                                        busy = Some(secs);
                                        None
                                    }
                                    Err(e) => {
                                        out.errors.push(format!("{}: industry jobs: {e}", acc.name));
                                        None
                                    }
                                }
                            } else {
                                out.without_job_scope.push(acc.name.clone());
                                Some(Vec::new())
                            };
                            // Skills (and the PI permission, asked for at the same login).
                            let has = |scope: &str| scopes.iter().any(|s| s == scope);
                            let mut needs_login = !has(SCOPE_SKILLS) || !has(SCOPE_PLANETS);
                            let skills_ok = jobs.is_some()
                                && (!has(SCOPE_SKILLS)
                                    || match fetch_skills(acc.character_id, &t.access_token) {
                                        Ok(s) => {
                                            out.skills.insert(acc.character_id, s);
                                            true
                                        }
                                        Err(EsiError::Status(403)) => {
                                            needs_login = true;
                                            add_missing(&mut acc.missing_scopes, SCOPE_SKILLS);
                                            true
                                        }
                                        Err(EsiError::Busy(secs)) => {
                                            busy = Some(secs);
                                            false
                                        }
                                        Err(e) => {
                                            out.errors.push(format!("{}: skills: {e}", acc.name));
                                            false
                                        }
                                    });
                            // PI colonies (Colonies tab), with the same permission
                            let colonies_ok = skills_ok
                                && (!has(SCOPE_PLANETS)
                                    || match crate::colonies::fetch_colonies(acc.character_id, &t.access_token, &mut planet_names) {
                                        Ok(c) => {
                                            out.colonies.insert(acc.character_id, c);
                                            true
                                        }
                                        Err(EsiError::Status(403)) => {
                                            needs_login = true;
                                            add_missing(&mut acc.missing_scopes, SCOPE_PLANETS);
                                            true
                                        }
                                        Err(EsiError::Busy(secs)) => {
                                            busy = Some(secs);
                                            false
                                        }
                                        Err(e) => {
                                            out.errors.push(format!("{}: PI colonies: {e}", acc.name));
                                            false
                                        }
                                    });
                            // implants (Fleet Planner): a login without the permission just flies with
                            // none, and the hub chip asks for a new login; a failure here doesn't stop the sync
                            if colonies_ok && has(SCOPE_IMPLANTS) {
                                match fetch_implants(acc.character_id, &t.access_token) {
                                    Ok(i) => {
                                        out.implants.insert(acc.character_id, i);
                                    }
                                    Err(EsiError::Status(403)) => add_missing(&mut acc.missing_scopes, SCOPE_IMPLANTS),
                                    Err(EsiError::Busy(secs)) => busy = Some(secs),
                                    Err(e) => out.errors.push(format!("{}: implants: {e}", acc.name)),
                                }
                            }
                            if needs_login {
                                out.without_new_scopes.push(acc.name.clone());
                            }
                            if let Some(jobs) = jobs.filter(|_| colonies_ok) {
                                summarise(&acc.name, &bps, &mut out.owned, &mut out.details);
                                summarise_copies(&acc.name, &bps, &mut out.copies);
                                // research/copy jobs whose blueprint isn't in the list
                                for j in &jobs {
                                    if j.activity.needs_original() && j.from_level.is_none() {
                                        out.in_jobs_unlisted.push(j.type_id);
                                    }
                                }
                                out.jobs.extend(jobs);
                                out.synced.push(acc.name.clone());
                                lookups.push(crate::character::Lookup {
                                    character_id: acc.character_id,
                                    token: t.access_token.clone(),
                                    blueprints: bps.iter().map(|b| b.type_id).collect(),
                                    scopes,
                                });
                            }
                        }
                        Err(EsiError::Busy(secs)) => busy = Some(secs),
                        Err(e) => out.errors.push(format!("{}: {e}", acc.name)),
                    }
                }
                Err(TokenError::Rejected) => {
                    acc.needs_login = true;
                    out.errors.push(format!("{}: login expired, please log in again", acc.name));
                }
                Err(TokenError::Other(e)) => out.errors.push(format!("{}: {e}", acc.name)),
            }
            out.accounts.push(acc);
        }
        // the hub's extras come last: nothing that goes wrong with them stops the sync above
        if busy.is_none() {
            let found = crate::character::fetch(&lookups, &known, &dir);
            for (id, scope) in found.refused {
                if let Some(acc) = out.accounts.iter_mut().find(|a| a.character_id == id) {
                    add_missing(&mut acc.missing_scopes, scope);
                }
            }
            out.info = found.info;
        }
        if let Some(secs) = busy {
            out.errors.push(net::busy_message(secs));
            out.busy = Some(secs);
        }
        if let Ok(mut g) = r.lock() {
            *g = Some(out);
        }
        ctx.request_repaint();
    });
    Sync { result }
}

/// Notes a permission EVE refused even though the login lists it (e.g. revoked on EVE's site).
fn add_missing(missing: &mut Vec<String>, scope: &str) {
    if !missing.iter().any(|m| m == scope) {
        missing.push(scope.to_string());
        missing.sort_by_key(|m| NEWER_SCOPES.iter().position(|s| s == m));
    }
}

pub fn accounts_path(dir: &Path) -> PathBuf {
    dir.join("accounts.json")
}

pub fn details_path(dir: &Path) -> PathBuf {
    dir.join("sync_details.json")
}

pub fn copies_path(dir: &Path) -> PathBuf {
    dir.join("sync_copies.json")
}

pub fn load_copies(path: &Path) -> HashMap<u32, Vec<SyncedCopy>> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_copies(path: &Path, copies: &HashMap<u32, Vec<SyncedCopy>>) {
    if let Ok(json) = serde_json::to_vec(copies) {
        let _ = atomic_write(path, &json);
    }
}

pub fn load_details(path: &Path) -> HashMap<u32, Vec<SyncedOriginal>> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_details(path: &Path, details: &HashMap<u32, Vec<SyncedOriginal>>) {
    if let Ok(json) = serde_json::to_vec(details) {
        let _ = atomic_write(path, &json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_matches_rfc7636_example() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn authorize_url_is_encoded() {
        let u = authorize_url("st", "ch");
        assert!(u.contains("redirect_uri=http%3A%2F%2Flocalhost%3A51791%2Fcallback"));
        assert!(u.contains("scope=esi-characters.read_blueprints.v1%20esi-industry.read_character_jobs.v1"));
        assert!(u.contains("client_id=397ffb1171354fa6a686dd5c37603d5d"));
        assert!(u.contains("code_challenge_method=S256"));
    }

    #[test]
    fn reads_character_from_jwt() {
        let payload = URL_SAFE_NO_PAD.encode(br#"{"sub":"CHARACTER:EVE:2112345678","name":"Unan Test","scp":"x"}"#);
        let token = format!("aGVhZGVy.{payload}.c2ln");
        assert_eq!(character_from_jwt(&token).unwrap(), (2112345678, "Unan Test".to_string()));
    }

    #[test]
    fn summarises_originals_only() {
        let json = r#"[
            {"item_id":1,"location_flag":"Hangar","location_id":60003760,"material_efficiency":9,"quantity":-1,"runs":-1,"time_efficiency":10,"type_id":32881},
            {"item_id":2,"location_flag":"Hangar","location_id":60003760,"material_efficiency":10,"quantity":-1,"runs":-1,"time_efficiency":4,"type_id":32881},
            {"item_id":3,"location_flag":"Hangar","location_id":60003760,"material_efficiency":10,"quantity":-2,"runs":10,"time_efficiency":20,"type_id":691},
            {"item_id":4,"location_flag":"Hangar","location_id":60003760,"material_efficiency":0,"quantity":3,"runs":-1,"time_efficiency":0,"type_id":1153}
        ]"#;
        let bps: Vec<EsiBlueprint> = serde_json::from_str(json).unwrap();
        let mut owned = HashMap::new();
        let mut details = HashMap::new();
        summarise("Alt", &bps, &mut owned, &mut details);
        assert_eq!(owned[&32881], Owned { qty: 2, me: 10, te: 10 });
        assert_eq!(details[&32881].len(), 2);
        assert_eq!((details[&32881][0].me, details[&32881][0].te), (10, 4), "best ME first");
        assert_eq!(owned[&1153], Owned { qty: 3, me: 0, te: 0 });
        assert!(!owned.contains_key(&691), "copies are ignored");

        let mut copies = HashMap::new();
        summarise_copies("Alt", &bps, &mut copies);
        assert_eq!(copies.len(), 1, "only the copy");
        assert_eq!(copies[&691], vec![SyncedCopy { character: "Alt".into(), me: 10, te: 20, runs: 10, count: 1 }]);
    }

    #[test]
    fn parses_esi_times() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_time("2026-11-26T10:15:30Z"), Some(1795688130));
        assert_eq!(format_remaining(2 * 86400 + 3 * 3600 + 59), "2d 3h");
        assert_eq!(format_remaining(4 * 3600 + 12 * 60), "4h 12m");
        assert_eq!(format_remaining(30), "<1m");
    }

    #[test]
    fn converts_jobs() {
        let bps: Vec<EsiBlueprint> = serde_json::from_str(
            r#"[{"item_id":7,"type_id":691,"quantity":-1,"material_efficiency":7,"time_efficiency":12,"runs":-1,"location_id":1,"location_flag":"Hangar"}]"#,
        )
        .unwrap();
        let jobs: Vec<EsiJob> = serde_json::from_str(r#"[
            {"activity_id":4,"blueprint_id":7,"blueprint_type_id":691,"runs":2,"start_date":"2026-11-26T00:00:00Z","end_date":"2026-11-26T10:00:00Z","status":"active","job_id":1,"installer_id":1,"facility_id":1,"station_id":1,"blueprint_location_id":1,"output_location_id":1,"duration":36000},
            {"activity_id":3,"blueprint_id":99,"blueprint_type_id":1001,"runs":1,"start_date":"2026-11-26T00:00:00Z","end_date":"2026-11-26T01:00:00Z","status":"ready"},
            {"activity_id":8,"blueprint_id":5,"blueprint_type_id":1002,"runs":1,"start_date":"2026-11-26T00:00:00Z","end_date":"2026-11-26T01:00:00Z","status":"active"},
            {"activity_id":4,"blueprint_id":6,"blueprint_type_id":1003,"runs":1,"start_date":"2026-11-20T00:00:00Z","end_date":"2026-11-21T01:00:00Z","status":"delivered"}
        ]"#).unwrap();
        let out = convert_jobs("Unan", &jobs, &bps);
        assert_eq!(out.len(), 2, "invention and delivered jobs are skipped");
        assert_eq!((out[0].activity, out[0].from_level, out[0].to_level()), (Activity::MeResearch, Some(7), Some(9)));
        assert_eq!(out[1].from_level, None, "blueprint not in the list");
        let mid = parse_time("2026-11-26T05:00:00Z").unwrap();
        assert!((out[0].progress(mid) - 0.5).abs() < 0.01 && out[0].is_running(mid));
        assert!(out[1].is_ready(mid));
    }

    #[test]
    fn research_targets() {
        let job = |activity, runs, from| Job {
            character: "x".into(),
            type_id: 1,
            activity,
            runs,
            from_level: Some(from),
            start: 0,
            end: 1,
            status: "active".into(),
        };
        assert_eq!(job(Activity::MeResearch, 2, 7).to_level(), Some(9), "ME: 1% per run");
        assert_eq!(job(Activity::TeResearch, 5, 4).to_level(), Some(14), "TE: 2% per run");
        assert_eq!(job(Activity::TeResearch, 5, 16).to_level(), Some(20), "TE caps at 20%");
    }

    #[test]
    fn reads_skills() {
        let s = parse_skills(r#"{"skills":[{"skill_id":2505,"active_skill_level":4,"trained_skill_level":5,"skillpoints_in_skill":181020},
            {"skill_id":2495,"active_skill_level":5,"trained_skill_level":5,"skillpoints_in_skill":256000}],"total_sp":5000000}"#)
            .unwrap();
        assert_eq!(s.levels.get(&2505), Some(&4), "the active level counts (Alpha clones), not the trained one");
        assert_eq!(s.levels.get(&2495), Some(&5));
        assert_eq!(s.total_sp, 5_000_000);
        assert!(parse_skills("{\"skills\":\"nope\"}").is_err());
    }

    #[test]
    fn reads_scopes_from_jwt() {
        let one = URL_SAFE_NO_PAD.encode(br#"{"scp":"esi-characters.read_blueprints.v1"}"#);
        let two = URL_SAFE_NO_PAD.encode(br#"{"scp":["a","esi-industry.read_character_jobs.v1"]}"#);
        assert_eq!(scopes_from_jwt(&format!("h.{one}.s")), vec!["esi-characters.read_blueprints.v1"]);
        assert!(scopes_from_jwt(&format!("h.{two}.s")).iter().any(|s| s == SCOPE_JOBS));
    }

    #[test]
    fn decodes_callback_params() {
        assert_eq!(url_decode("abc%2Bdef%3D%3D"), "abc+def==");
        assert_eq!(url_decode("a+b"), "a b");
    }

    #[test]
    fn callback_round_trip() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.write_all(b"GET /callback?code=abc%2D123&state=xyz HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            out
        });
        let (stream, _) = listener.accept().unwrap();
        let r = handle_callback(stream, "xyz").unwrap();
        assert_eq!(r.unwrap(), "abc-123");
        assert!(t.join().unwrap().contains("Logged in"));
    }

    #[test]
    fn outdated_scopes() {
        let all: Vec<String> = SCOPES.split(' ').map(String::from).collect();
        assert!(missing_scopes(&all).is_empty());
        let old = vec!["esi-characters.read_blueprints.v1".to_string(), SCOPE_JOBS.to_string()];
        assert_eq!(missing_scopes(&old), vec![SCOPE_SKILLS, SCOPE_PLANETS, SCOPE_IMPLANTS, SCOPE_QUEUE, SCOPE_WALLET, SCOPE_ASSETS]);
        assert_eq!(parse_implants("[22553, 27102]").unwrap(), vec![22553, 27102]);
        let mut m = vec![SCOPE_PLANETS.to_string()];
        add_missing(&mut m, SCOPE_JOBS);
        add_missing(&mut m, SCOPE_JOBS);
        assert_eq!(m, vec![SCOPE_JOBS, SCOPE_PLANETS]);
        for s in NEWER_SCOPES {
            assert_ne!(scope_use(s).0, "Other permission");
        }
        // older accounts.json has no missing_scopes; an empty list isn't written
        let a: Account = serde_json::from_str(r#"{"character_id":1,"name":"A","refresh_token":"x"}"#).unwrap();
        assert!(a.missing_scopes.is_empty());
        assert!(!serde_json::to_string(&a).unwrap().contains("missing_scopes"));
    }
}
