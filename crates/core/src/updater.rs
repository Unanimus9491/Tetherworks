//! In-app updates from the GitHub releases of this repo.
//!
//! The app asks GitHub for the latest release. If it's newer than this build, it can download
//! the release's exe and swap it in: Windows won't let a running exe be overwritten, but it can be
//! renamed, so the running copy is moved aside, the new one put in its place, and the app restarts.
//! The old copy is removed on the next start.

use crate::gamedata::{USER_AGENT, VERSION};
use serde::Deserialize;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const REPO: &str = "Unanimus9491/Tetherworks";
pub const ASSET_NAME: &str = "Tetherworks.exe";
/// The exe's names before the renames. An update from a copy with one of these names installs
/// as Tetherworks.exe beside it.
const LEGACY_EXES: &[&str] = &["EVE-BPO-Tracker.exe", "Slipway.exe"];
/// The app becomes Artifex Horizon at 1.0. This build already accepts that release's exe and
/// finds the renamed repo, so it can update straight into 1.0 (see the rename plan).
const NEXT_REPO: &str = "Unanimus9491/ArtifexHorizon";
const NEXT_ASSET_NAME: &str = "ArtifexHorizon.exe";

pub fn releases_page() -> String {
    format!("https://github.com/{REPO}/releases/latest")
}

/// "v0.3.10" / "0.3.10" -> (0, 3, 10). Anything after a '-' (pre-release) is ignored.
pub fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let core = s.split(['-', '+']).next()?;
    let mut it = core.split('.').map(|p| p.parse::<u32>().ok());
    Some((it.next()??, it.next().flatten().unwrap_or(0), it.next().flatten().unwrap_or(0)))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

#[derive(Clone, Debug)]
pub struct UpdateInfo {
    pub version: String,
    pub notes: String,
    pub url: String,
    pub size: u64,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

fn pick_update(json: &str, current: &str) -> Result<Option<UpdateInfo>, String> {
    let r: Release = serde_json::from_str(json).map_err(|e| format!("Unexpected reply from GitHub: {e}"))?;
    if r.draft || r.prerelease || !is_newer(&r.tag_name, current) {
        return Ok(None);
    }
    // Prefer the post-rename exe; either one installs over the running copy under its own name.
    let named = |n: &str| r.assets.iter().find(|a| a.name.eq_ignore_ascii_case(n));
    let asset = named(NEXT_ASSET_NAME)
        .or_else(|| named(ASSET_NAME))
        .ok_or_else(|| format!("Release {} has no {ASSET_NAME} attached yet. Try again in a few minutes.", r.tag_name))?;
    Ok(Some(UpdateInfo {
        version: r.tag_name.trim_start_matches(['v', 'V']).to_string(),
        notes: r.body.unwrap_or_default().trim().to_string(),
        url: asset.browser_download_url.clone(),
        size: asset.size,
    }))
}

/// Ok(None) = up to date (or no public release to compare against).
pub fn check_latest() -> Result<Option<UpdateInfo>, String> {
    // GitHub redirects a renamed repo, so REPO keeps working after the rename. NEXT_REPO is the
    // fallback in case that redirect ever stops.
    for repo in [REPO, NEXT_REPO] {
        let url = format!("https://api.github.com/repos/{repo}/releases/latest");
        let mut resp = match crate::net::api()
            .get(&url)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "application/vnd.github+json")
            .call()
        {
            Ok(r) => r,
            // No releases yet, or the repo isn't public (or isn't there): try the next name.
            Err(ureq::Error::StatusCode(404)) => continue,
            // GitHub limits update checks per hour (the start-up check stays quiet about it).
            Err(ureq::Error::StatusCode(403 | 429)) => return Err("GitHub is busy right now. Try again later.".into()),
            Err(e) => return Err(crate::net::describe(&e, "GitHub")),
        };
        let text = resp.body_mut().read_to_string().map_err(|e| crate::net::describe(&e, "GitHub"))?;
        return pick_update(&text, VERSION);
    }
    Ok(None)
}

// ----------------------------------------------------------------------------- background work
#[derive(Default)]
pub struct Status {
    /// Result of a check: Some(Ok(Some(..))) = update available.
    pub check: Option<Result<Option<UpdateInfo>, String>>,
    pub downloaded: u64,
    pub total: u64,
    /// Result of download + install: Ok(path of the new exe to launch).
    pub install: Option<Result<PathBuf, String>>,
}
pub type Shared = Arc<Mutex<Status>>;

pub fn spawn_check(ctx: eframe::egui::Context) -> Shared {
    let st: Shared = Default::default();
    let s = st.clone();
    std::thread::spawn(move || {
        let r = check_latest();
        if let Ok(mut g) = s.lock() {
            g.check = Some(r);
        }
        ctx.request_repaint();
    });
    st
}

pub fn spawn_install(info: UpdateInfo, ctx: eframe::egui::Context) -> Shared {
    let st: Shared = Default::default();
    let s = st.clone();
    std::thread::spawn(move || {
        let r = download_and_swap(&info, &s, &ctx);
        if let Ok(mut g) = s.lock() {
            g.install = Some(r);
        }
        ctx.request_repaint();
    });
    st
}

fn old_path(exe: &Path) -> PathBuf {
    exe.with_extension("exe.old")
}

/// Where an update gets installed: over the running exe, or as Tetherworks.exe beside it
/// if the running copy still has the pre-rename name.
fn target_for(exe: &Path) -> PathBuf {
    let legacy = exe.file_name().and_then(|n| n.to_str()).is_some_and(|n| LEGACY_EXES.iter().any(|l| n.eq_ignore_ascii_case(l)));
    if legacy { exe.with_file_name(ASSET_NAME) } else { exe.to_path_buf() }
}

fn download_and_swap(info: &UpdateInfo, st: &Shared, ctx: &eframe::egui::Context) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("Couldn't find the running app: {e}"))?;
    swap_in(&exe, info, &mut |done, total| {
        if let Ok(mut g) = st.lock() {
            g.downloaded = done;
            g.total = total;
        }
        ctx.request_repaint();
    })
}

/// Downloads `info` and installs it (see `target_for`), keeping the running file as `<exe>.old`.
/// Returns the path of the new exe to launch.
fn swap_in(exe: &Path, info: &UpdateInfo, progress: &mut dyn FnMut(u64, u64)) -> Result<PathBuf, String> {
    let exe = exe.to_path_buf();
    let target = target_for(&exe);
    let new = target.with_extension("exe.download");

    // 1. download next to the current exe (same drive, so the swap is a simple rename)
    let mut resp = crate::net::download()
        .get(&info.url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|e| format!("Download failed. {}", crate::net::describe(&e, "GitHub")))?;
    let mut reader = resp.body_mut().as_reader();
    let mut out = std::fs::File::create(&new).map_err(|e| permission_hint(e, &exe))?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(n) => n,
            Err(e) => {
                drop(out);
                let _ = std::fs::remove_file(&new);
                return Err(format!("Download interrupted: {e}"));
            }
        };
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        done += n as u64;
        progress(done, info.size);
    }
    out.sync_all().map_err(|e| e.to_string())?;
    drop(out);

    // 2. sanity checks: complete, and actually a Windows program
    let check = (|| {
        if info.size > 0 && done != info.size {
            return Err(format!("Download was incomplete ({done} of {} bytes).", info.size));
        }
        let mut head = [0u8; 2];
        std::fs::File::open(&new).and_then(|mut f| f.read_exact(&mut head)).map_err(|e| e.to_string())?;
        if &head != b"MZ" {
            return Err("The downloaded file isn't a Windows program.".into());
        }
        Ok(())
    })();
    if let Err(e) = check {
        let _ = std::fs::remove_file(&new);
        return Err(e);
    }

    // 3. swap: move the running exe aside, put the new one in its place
    let old = old_path(&exe);
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).map_err(|e| {
        let _ = std::fs::remove_file(&new);
        permission_hint(e, &exe)
    })?;
    if let Err(e) = std::fs::rename(&new, &target) {
        let _ = std::fs::rename(&old, &exe); // put things back
        let _ = std::fs::remove_file(&new);
        return Err(permission_hint(e, &exe));
    }
    Ok(target)
}

fn permission_hint(e: std::io::Error, exe: &Path) -> String {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        format!(
            "Windows didn't allow the app to replace itself in {}. Move the exe to a folder you own \
             (e.g. Documents or Desktop), or download the new version from the releases page.",
            exe.parent().map(|p| p.display().to_string()).unwrap_or_default()
        )
    } else {
        e.to_string()
    }
}

/// If the running exe still has a pre-rename name (Slipway.exe, EVE-BPO-Tracker.exe), renames it
/// to Tetherworks.exe in the same folder. Windows allows renaming a running program. Call once at
/// start-up, after `clean_up_old`. Returns the old file name when it renamed, for a one-time notice.
/// Does nothing off Windows, in screenshot runs, if Tetherworks.exe already exists there, or if the
/// rename fails (e.g. a protected folder): the next update installs as Tetherworks.exe anyway.
pub fn rename_legacy_exe() -> Option<String> {
    if !cfg!(windows) || std::env::var_os("BPO_SCREENSHOT").is_some() {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    rename_legacy(&exe)
}

/// Where a pre-rename exe should be renamed to: `None` if it already has the current name, or if
/// a file with the current name is already in the folder (never overwrite it).
fn rename_target(exe: &Path) -> Option<PathBuf> {
    let target = target_for(exe);
    (target != exe && !target.exists()).then_some(target)
}

fn rename_legacy(exe: &Path) -> Option<String> {
    let target = rename_target(exe)?;
    let old = exe.file_name()?.to_string_lossy().into_owned();
    std::fs::rename(exe, &target).ok().map(|_| old)
}

/// Remove the copy left behind by the last update. Call at start-up.
///
/// Right after an update the previous copy is still closing and Windows keeps its file locked,
/// so this keeps retrying in the background for up to 30 seconds.
pub fn clean_up_old() {
    let Ok(exe) = std::env::current_exe() else { return };
    let _ = std::fs::remove_file(exe.with_extension("exe.download")); // once only: an update may start soon
    let mut left = vec![old_path(&exe)];
    if let Some(dir) = exe.parent() {
        left.extend(LEGACY_EXES.iter().map(|l| old_path(&dir.join(l)))); // after an update that renamed the exe
    }
    std::thread::spawn(move || {
        for _ in 0..60 {
            left.retain(|p| p.exists() && std::fs::remove_file(p).is_err());
            if left.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    });
}

/// Start the freshly installed exe. The caller then closes this one.
/// The flag makes the new copy wait for this one to close instead of handing off to it.
pub fn relaunch(exe: &Path) -> Result<(), String> {
    std::process::Command::new(exe)
        .arg(crate::instance::AFTER_UPDATE_ARG)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Couldn't restart the app: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.3.10"), Some((0, 3, 10)));
        assert_eq!(parse_version("1.2"), Some((1, 2, 0)));
        assert!(is_newer("v0.3.10", "0.3.9"));
        assert!(is_newer("v1.0.0", "0.9.9"));
        assert!(!is_newer("v0.3.2", "0.3.2"));
        assert!(!is_newer("v0.3.1", "0.3.2"));
        assert!(!is_newer("nonsense", "0.3.2"));
    }

    #[test]
    fn picks_release_asset() {
        let json = r#"{"tag_name":"v0.4.0","body":"New stuff","draft":false,"prerelease":false,
            "assets":[{"name":"Tetherworks.exe","browser_download_url":"https://github.com/x/y/releases/download/v0.4.0/Tetherworks.exe","size":1234}]}"#;
        let u = pick_update(json, "0.3.2").unwrap().unwrap();
        assert_eq!((u.version.as_str(), u.size, u.notes.as_str()), ("0.4.0", 1234, "New stuff"));
        assert!(pick_update(json, "0.4.0").unwrap().is_none(), "same version");
        let no_asset = r#"{"tag_name":"v0.4.0","assets":[]}"#;
        assert!(pick_update(no_asset, "0.3.2").is_err(), "release still building");
        let pre = r#"{"tag_name":"v0.5.0","prerelease":true,"assets":[]}"#;
        assert!(pick_update(pre, "0.3.2").unwrap().is_none());
    }

    #[test]
    fn picks_renamed_asset_first() {
        let only_next = r#"{"tag_name":"v1.0.0","assets":[
            {"name":"ArtifexHorizon.exe","browser_download_url":"https://example.com/ArtifexHorizon.exe","size":1}]}"#;
        assert_eq!(pick_update(only_next, "0.9.2").unwrap().unwrap().url, "https://example.com/ArtifexHorizon.exe");
        let both = r#"{"tag_name":"v1.0.0","assets":[
            {"name":"Tetherworks.exe","browser_download_url":"https://example.com/Tetherworks.exe","size":1},
            {"name":"artifexhorizon.EXE","browser_download_url":"https://example.com/ArtifexHorizon.exe","size":2}]}"#;
        let u = pick_update(both, "0.9.2").unwrap().unwrap();
        assert_eq!((u.url.as_str(), u.size), ("https://example.com/ArtifexHorizon.exe", 2), "prefers the new name");
        let other = r#"{"tag_name":"v1.0.0","assets":[{"name":"Something.exe","browser_download_url":"x","size":1}]}"#;
        assert!(pick_update(other, "0.9.2").is_err());
    }

    /// Serves `body` once over plain HTTP on localhost.
    fn serve_once(body: Vec<u8>) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(&body);
            }
        });
        format!("http://127.0.0.1:{port}/Tetherworks.exe")
    }

    #[test]
    fn swaps_in_new_exe_and_keeps_old() {
        let dir = std::env::temp_dir().join("bpo-test-update");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Tetherworks.exe");
        std::fs::write(&exe, b"MZ old version").unwrap();
        let body = b"MZ new version!".to_vec();
        let info = UpdateInfo { version: "9.9.9".into(), notes: String::new(), url: serve_once(body.clone()), size: body.len() as u64 };
        let mut last = 0;
        let out = swap_in(&exe, &info, &mut |d, _| last = d).unwrap();
        assert_eq!(out, exe);
        assert_eq!(std::fs::read(&exe).unwrap(), body);
        assert_eq!(std::fs::read(old_path(&exe)).unwrap(), b"MZ old version");
        assert_eq!(last, body.len() as u64);
    }

    #[test]
    fn rejects_bad_download_and_keeps_current() {
        let dir = std::env::temp_dir().join("bpo-test-update-bad");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Tetherworks.exe");
        std::fs::write(&exe, b"MZ old version").unwrap();
        let body = b"<html>not an exe</html>".to_vec();
        let info = UpdateInfo { version: "9.9.9".into(), notes: String::new(), url: serve_once(body.clone()), size: body.len() as u64 };
        assert!(swap_in(&exe, &info, &mut |_, _| {}).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ old version", "current exe untouched");
        assert!(!exe.with_extension("exe.download").exists(), "partial download cleaned up");
    }

    #[test]
    fn renames_legacy_exe_on_update() {
        let dir = std::env::temp_dir().join("bpo-test-update-legacy");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("EVE-BPO-Tracker.exe");
        std::fs::write(&exe, b"MZ old version").unwrap();
        let body = b"MZ new version!".to_vec();
        let info = UpdateInfo { version: "9.9.9".into(), notes: String::new(), url: serve_once(body.clone()), size: body.len() as u64 };
        let out = swap_in(&exe, &info, &mut |_, _| {}).unwrap();
        assert_eq!(out, dir.join("Tetherworks.exe"), "installs under the new name");
        assert_eq!(std::fs::read(&out).unwrap(), body);
        assert!(!exe.exists(), "old name gone");
        assert_eq!(std::fs::read(dir.join("EVE-BPO-Tracker.exe.old")).unwrap(), b"MZ old version");
    }

    #[test]
    fn swap_paths() {
        assert_eq!(target_for(Path::new(r"C:\Tools\Tetherworks.exe")), Path::new(r"C:\Tools\Tetherworks.exe"));
        assert_eq!(target_for(Path::new("eve-bpo-tracker.exe")), Path::new("Tetherworks.exe"));
        assert_eq!(target_for(Path::new("Slipway.exe")), Path::new("Tetherworks.exe"));
        let exe = Path::new(r"C:\Tools\Tetherworks.exe");
        assert_eq!(old_path(exe), Path::new(r"C:\Tools\Tetherworks.exe.old"));
    }

    #[test]
    fn renames_legacy_exe_at_start() {
        let dir = std::env::temp_dir().join(format!("tetherworks-test-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // already the current name: nothing to do
        let current = dir.join("Tetherworks.exe");
        assert_eq!(rename_target(&current), None);
        // old names rename to Tetherworks.exe
        for name in ["Slipway.exe", "EVE-BPO-Tracker.exe", "slipway.EXE"] {
            let exe = dir.join(name);
            std::fs::write(&exe, b"MZ app").unwrap();
            assert_eq!(rename_legacy(&exe).as_deref(), Some(name));
            assert!(!exe.exists(), "old name gone");
            assert_eq!(std::fs::read(&current).unwrap(), b"MZ app");
            std::fs::remove_file(&current).unwrap();
        }
        // never overwrites an existing Tetherworks.exe
        let exe = dir.join("Slipway.exe");
        std::fs::write(&exe, b"MZ old").unwrap();
        std::fs::write(&current, b"MZ newer download").unwrap();
        assert_eq!(rename_legacy(&exe), None);
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ old", "left as it was");
        assert_eq!(std::fs::read(&current).unwrap(), b"MZ newer download");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
