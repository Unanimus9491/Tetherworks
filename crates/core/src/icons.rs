//! Item images from EVE's image server (and website icons for the hub's links), loaded on
//! background threads and cached on disk. Cache file names match the Python version, so an
//! existing icon cache is reused.

use crate::gamedata::{Entry, USER_AGENT};
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Condvar, Mutex};

/// Newest requests first, so what's on screen now loads before cards you scrolled past.
type JobStack = Arc<(Mutex<Vec<Job>>, Condvar)>;

const WORKERS: usize = 6;

enum Slot {
    Loading,
    Ready(TextureHandle),
    Failed,
}

struct Job {
    key: String,
    url: String,
    path: PathBuf,
    /// `url` is a website's origin: find its icon (favicon.ico, or the page's `<link rel="icon">`).
    favicon: bool,
    /// Website icons: draw as a Solus Gold silhouette (else the site's own colours).
    gold: bool,
    /// Fetch it again once the saved copy is this old (the old one is used if that fails).
    max_age: Option<std::time::Duration>,
}

/// Characters can change their portrait, so it's fetched again each week.
const PORTRAIT_AGE: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

/// A site that had no usable icon isn't asked again for a week.
const NO_ICON_RETRY: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

pub struct Icons {
    slots: HashMap<String, Slot>,
    jobs: JobStack,
    results: Receiver<(String, Option<ColorImage>)>,
    dir: PathBuf,
}

pub fn key_and_url(e: &Entry) -> (String, String) {
    if e.tab == "Ships" {
        (format!("r{}", e.product_id), format!("https://images.evetech.net/types/{}/render?size=128", e.product_id))
    } else if e.kind == "reaction" {
        (format!("b{}", e.id), format!("https://images.evetech.net/types/{}/bp?size=64", e.id))
    } else {
        (format!("i{}", e.product_id), format!("https://images.evetech.net/types/{}/icon?size=64", e.product_id))
    }
}

fn decode(bytes: &[u8]) -> Option<ColorImage> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, img.as_raw()))
}

/// Pictures are kept no bigger than this: plenty for a hub tile on a 4K screen.
const PICTURE_MAX: u32 = 256;

/// Reads a picture the user chose: as a PNG to save (shrunk if it's big), and to draw.
pub fn read_picture(path: &std::path::Path) -> Result<(Vec<u8>, ColorImage), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Couldn't open that file: {e}"))?;
    let mut img = image::load_from_memory(&bytes).map_err(|_| "Couldn't read that as a picture. Use a PNG, JPG, ICO or BMP.".to_string())?;
    if img.width().max(img.height()) > PICTURE_MAX {
        img = img.resize(PICTURE_MAX, PICTURE_MAX, image::imageops::FilterType::Lanczos3);
    }
    let img = img.to_rgba8();
    let mut png = std::io::Cursor::new(Vec::new());
    img.write_to(&mut png, image::ImageFormat::Png).map_err(|e| format!("Couldn't save that picture: {e}"))?;
    let shown = ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
    Ok((png.into_inner(), shown))
}

fn download(url: &str, limit: u64) -> Option<Vec<u8>> {
    let mut resp = crate::net::icons().get(url).header("User-Agent", USER_AGENT).call().ok()?;
    let mut bytes = Vec::new();
    resp.body_mut().as_reader().take(limit).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn fetch(job: &Job) -> Option<ColorImage> {
    if job.favicon {
        return fetch_favicon(job).map(|img| if job.gold { gold_silhouette(img) } else { img });
    }
    let saved = std::fs::read(&job.path).ok().and_then(|b| decode(&b)).map(|img| if job.gold { gold_silhouette(img) } else { img });
    if job.url.is_empty() {
        return saved; // a picture of the user's own: only ever on disk
    }
    let stale = |max| std::fs::metadata(&job.path).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e > max));
    if saved.is_some() && !job.max_age.is_some_and(stale) {
        return saved;
    }
    let fresh = download(&job.url, 4 * 1024 * 1024).and_then(|bytes| Some((decode(&bytes)?, bytes)));
    match fresh {
        Some((img, bytes)) => {
            let _ = std::fs::write(&job.path, &bytes);
            Some(img)
        }
        None => saved,
    }
}

/// A website's icon: `/favicon.ico`, else the icons its front page links to. Formats we can't
/// draw (e.g. SVG) count as none; a site that answered but had none is skipped for a week (one we
/// couldn't reach at all, e.g. offline, is tried again next launch).
fn fetch_favicon(job: &Job) -> Option<ColorImage> {
    if let Ok(bytes) = std::fs::read(&job.path)
        && let Some(img) = decode(&bytes)
    {
        return Some(img);
    }
    let none = job.path.with_extension("none");
    if std::fs::metadata(&none).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e < NO_ICON_RETRY)) {
        return None;
    }
    let origin = &job.url;
    let mut reached = false;
    let found = (|| {
        if let Some(bytes) = download(&format!("{origin}/favicon.ico"), 1024 * 1024) {
            reached = true;
            if let Some(img) = decode(&bytes) {
                return Some((bytes, img));
            }
        }
        let page = download(origin, 512 * 1024)?;
        reached = true;
        icon_links(&String::from_utf8_lossy(&page), origin).iter().take(4).find_map(|u| {
            let bytes = download(u, 1024 * 1024)?;
            let img = decode(&bytes)?;
            Some((bytes, img))
        })
    })();
    match found {
        Some((bytes, img)) => {
            let _ = std::fs::write(&job.path, &bytes);
            let _ = std::fs::remove_file(&none);
            Some(img)
        }
        None => {
            if reached {
                let _ = std::fs::write(&none, b"");
            }
            None
        }
    }
}

/// Solus Gold, the colour every site icon on the hub is drawn in.
const SOLUS_GOLD: [u8; 3] = [0xFF, 0xAE, 0x00];

/// Every site icon becomes a Solus Gold silhouette, so they match each other and the theme, and
/// dark (or light) icons still show on the dark cards.
/// - Icons with see-through parts (most favicons): their shape, in gold.
/// - Solid square icons: whatever stands out from the background colour (taken from the edge
///   pixels) becomes gold, the background see-through.
pub fn gold_silhouette(mut img: ColorImage) -> ColorImage {
    let lum = |c: egui::Color32| {
        let [r, g, b, _] = c.to_srgba_unmultiplied();
        (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0
    };
    let gold = |a: f32| egui::Color32::from_rgba_unmultiplied(SOLUS_GOLD[0], SOLUS_GOLD[1], SOLUS_GOLD[2], (a.clamp(0.0, 1.0) * 255.0).round() as u8);
    let n = img.pixels.len().max(1);
    let clear = img.pixels.iter().filter(|c| c.a() < 128).count();
    if clear * 100 / n >= 15 {
        for c in img.pixels.iter_mut() {
            *c = gold(c.a() as f32 / 255.0);
        }
        return img;
    }
    // solid icon: the background is the edge's average brightness
    let [w, h] = img.size;
    let edge: Vec<f32> = (0..w).flat_map(|x| [(x, 0), (x, h.saturating_sub(1))]).chain((0..h).flat_map(|y| [(0, y), (w.saturating_sub(1), y)])).map(|(x, y)| lum(img.pixels[y * w + x])).collect();
    let bg = edge.iter().sum::<f32>() / edge.len().max(1) as f32;
    let ink: Vec<f32> = img.pixels.iter().map(|c| (lum(*c) - bg).abs() * c.a() as f32 / 255.0).collect();
    let max = ink.iter().cloned().fold(0.0f32, f32::max);
    for (c, k) in img.pixels.iter_mut().zip(ink) {
        *c = gold(if max > 0.05 { k / max } else { 1.0 });
    }
    img
}

/// The scheme and host of a web address ("https://janice.e-351.com"), if it has one.
pub fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?;
    (!host.is_empty()).then(|| format!("{}://{}", scheme.to_ascii_lowercase(), host.to_ascii_lowercase()))
}

/// Icon addresses linked from a page's `<link rel="… icon …" href="…">` tags, absolute, in order
/// (bitmap formats before SVG, which we can't draw anyway).
pub fn icon_links(html: &str, origin: &str) -> Vec<String> {
    let attr = |tag: &str, name: &str| -> Option<String> {
        let lower = tag.to_ascii_lowercase();
        let mut from = 0;
        while let Some(i) = lower[from..].find(name) {
            let at = from + i;
            from = at + name.len();
            // a whole attribute name followed by =
            if at > 0 && !lower.as_bytes()[at - 1].is_ascii_whitespace() {
                continue;
            }
            let rest = lower[at + name.len()..].trim_start();
            let Some(rest) = rest.strip_prefix('=') else { continue };
            let rest_orig = &tag[tag.len() - rest.len()..];
            let rest_orig = rest_orig.trim_start();
            let (q, body) = match rest_orig.chars().next()? {
                c @ ('"' | '\'') => (Some(c), &rest_orig[1..]),
                _ => (None, rest_orig),
            };
            let end = match q {
                Some(c) => body.find(c)?,
                None => body.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(body.len()),
            };
            return Some(body[..end].trim().to_string());
        }
        None
    };
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = lower[from..].find("<link") {
        let start = from + i;
        let end = lower[start..].find('>').map_or(lower.len(), |e| start + e);
        from = end;
        let tag = &html[start..end];
        let Some(rel) = attr(tag, "rel") else { continue };
        let rel = rel.to_ascii_lowercase();
        if !rel.split_whitespace().any(|w| w == "icon" || w == "apple-touch-icon") {
            continue;
        }
        let Some(href) = attr(tag, "href").filter(|h| !h.is_empty() && !h.starts_with("data:")) else { continue };
        let abs = if href.starts_with("http://") || href.starts_with("https://") {
            href
        } else if let Some(rest) = href.strip_prefix("//") {
            format!("https://{rest}")
        } else if href.starts_with('/') {
            format!("{origin}{href}")
        } else {
            format!("{origin}/{href}")
        };
        out.push(abs);
    }
    out.sort_by_key(|u| u.to_ascii_lowercase().ends_with(".svg"));
    out
}

impl Icons {
    pub fn new(dir: PathBuf, ctx: egui::Context) -> Self {
        let jobs: JobStack = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
        let (res_tx, res_rx) = channel();
        for _ in 0..WORKERS {
            let jobs = jobs.clone();
            let tx = res_tx.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                loop {
                    let job = {
                        let (lock, cvar) = &*jobs;
                        let Ok(mut stack) = lock.lock() else { return };
                        loop {
                            if let Some(j) = stack.pop() {
                                break j;
                            }
                            stack = match cvar.wait(stack) {
                                Ok(s) => s,
                                Err(_) => return,
                            };
                        }
                    };
                    let img = fetch(&job);
                    if tx.send((job.key, img)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Self { slots: HashMap::new(), jobs, results: res_rx, dir }
    }

    /// Turn finished downloads into textures. Call once per frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok((key, img)) = self.results.try_recv() {
            let slot = match img {
                Some(img) => {
                    // small website icons are drawn at whole multiples of their pixels (see the
                    // hub's links), so they stay crisp instead of smudged
                    let small = (key.starts_with("site_") || key.starts_with("link_")) && img.size[0].max(img.size[1]) < 48;
                    Slot::Ready(ctx.load_texture(&key, img, if small { TextureOptions::NEAREST } else { TextureOptions::LINEAR }))
                }
                None => Slot::Failed, // don't retry this session
            };
            self.slots.insert(key, slot);
        }
    }

    /// Texture for an entry, queuing a load the first time it's asked for.
    pub fn get(&mut self, e: &Entry) -> Option<&TextureHandle> {
        let (key, url) = key_and_url(e);
        self.get_keyed(key, url)
    }

    /// An item's icon by type ID (materials, components, products).
    pub fn item(&mut self, type_id: u32) -> Option<&TextureHandle> {
        self.get_keyed(format!("i{type_id}"), format!("https://images.evetech.net/types/{type_id}/icon?size=64"))
    }

    /// A blueprint's or reaction formula's own image by type ID.
    pub fn blueprint(&mut self, type_id: u32) -> Option<&TextureHandle> {
        self.get_keyed(format!("b{type_id}"), format!("https://images.evetech.net/types/{type_id}/bp?size=64"))
    }

    /// A character's portrait. None while loading, or if it can't be had (draw their initials).
    pub fn portrait(&mut self, character_id: u64) -> Option<&TextureHandle> {
        let key = format!("portrait_{character_id}");
        self.queue(key.clone(), key, format!("https://images.evetech.net/characters/{character_id}/portrait?size=256"), false, false, Some(PORTRAIT_AGE))
    }

    /// A website's icon (cached on disk as `site_<host>`), for the hub's links: as a Solus Gold
    /// silhouette (`gold`) or in the site's own colours. None while loading or if the site has none
    /// we can draw.
    pub fn site(&mut self, url: &str, gold: bool) -> Option<&TextureHandle> {
        let origin = origin(url)?;
        let host = origin.split_once("://").map_or(origin.as_str(), |(_, h)| h).replace([':', '/', '\\'], "_");
        let file = format!("site_{host}");
        let key = format!("{file}{}", if gold { "" } else { "_colour" });
        self.queue(key, file, origin, true, gold, None)
    }

    /// A link's own picture, saved in the icons folder as `<file>.png` (see `read_picture`).
    pub fn picture(&mut self, file: &str, gold: bool) -> Option<&TextureHandle> {
        let key = format!("{file}{}", if gold { "" } else { "_colour" });
        self.queue(key, file.to_string(), String::new(), false, gold, None)
    }

    fn get_keyed(&mut self, key: String, url: String) -> Option<&TextureHandle> {
        let file = key.clone();
        self.queue(key, file, url, false, false, None)
    }

    fn queue(&mut self, key: String, file: String, url: String, favicon: bool, gold: bool, max_age: Option<std::time::Duration>) -> Option<&TextureHandle> {
        if !self.slots.contains_key(&key) {
            let path = self.dir.join(format!("{file}.png"));
            self.slots.insert(key.clone(), Slot::Loading);
            let (lock, cvar) = &*self.jobs;
            if let Ok(mut stack) = lock.lock() {
                stack.push(Job { key: key.clone(), url, path, favicon, gold, max_age });
                cvar.notify_one();
            }
        }
        match self.slots.get(&key) {
            Some(Slot::Ready(t)) => Some(t),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_chosen_pictures() {
        let dir = std::env::temp_dir().join(format!("tetherworks-pic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (big, small, text) = (dir.join("big.bmp"), dir.join("small.png"), dir.join("note.png"));
        image::RgbaImage::from_pixel(1024, 512, image::Rgba([200, 10, 10, 255])).save_with_format(&big, image::ImageFormat::Bmp).unwrap();
        image::RgbaImage::from_pixel(16, 16, image::Rgba([0, 0, 0, 0])).save(&small).unwrap();
        std::fs::write(&text, "not a picture").unwrap();
        let (png, shown) = read_picture(&big).unwrap();
        assert_eq!(shown.size, [256, 128], "shrunk, keeping its shape");
        assert_eq!(decode(&png).unwrap().size, [256, 128]);
        assert_eq!(read_picture(&small).unwrap().1.size, [16, 16], "small ones aren't blown up");
        assert!(read_picture(&text).is_err());
        assert!(read_picture(&dir.join("gone.png")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn origins() {
        assert_eq!(origin("https://janice.e-351.com/a/b?c").as_deref(), Some("https://janice.e-351.com"));
        assert_eq!(origin("HTTP://Example.COM:8080").as_deref(), Some("http://example.com:8080"));
        assert_eq!(origin("ftp://x.y"), None);
        assert_eq!(origin("janice.e-351.com"), None);
    }

    #[test]
    fn finds_icon_links() {
        let html = r#"<head><link rel="stylesheet" href="/a.css">
            <link rel="icon" type="image/svg+xml" href="/icon.svg">
            <LINK HREF='favicon-32.png' REL='shortcut icon'>
            <link rel=apple-touch-icon href=//cdn.example.com/apple.png>
            <link rel="mask-icon" href="/mask.svg"></head>"#;
        assert_eq!(
            icon_links(html, "https://example.com"),
            vec!["https://example.com/favicon-32.png", "https://cdn.example.com/apple.png", "https://example.com/icon.svg"]
        );
    }

    #[test]
    fn decodes_ico() {
        // a 1×1 ICO holding a 32-bit BMP
        let mut ico: Vec<u8> = vec![0, 0, 1, 0, 1, 0, 1, 1, 0, 0, 1, 0, 32, 0];
        let bmp: Vec<u8> = [
            &40u32.to_le_bytes()[..], &1i32.to_le_bytes(), &2i32.to_le_bytes(), &1u16.to_le_bytes(), &32u16.to_le_bytes(),
            &0u32.to_le_bytes(), &0u32.to_le_bytes(), &0i32.to_le_bytes(), &0i32.to_le_bytes(), &0u32.to_le_bytes(), &0u32.to_le_bytes(),
            &[0x00, 0xAE, 0xFF, 0xFF], &[0, 0, 0, 0],
        ]
        .concat();
        ico.extend_from_slice(&(bmp.len() as u32).to_le_bytes());
        ico.extend_from_slice(&22u32.to_le_bytes());
        ico.extend_from_slice(&bmp);
        let img = decode(&ico).expect("ico decodes");
        assert_eq!(img.size, [1, 1]);
    }

    #[test]
    fn icons_turn_gold() {
        let px = |r, g, b, a| egui::Color32::from_rgba_unmultiplied(r, g, b, a);
        let img = |w, h, pixels: Vec<egui::Color32>| ColorImage { size: [w, h], pixels, source_size: egui::vec2(w as f32, h as f32) };
        // a shape on a see-through background: same shape, all gold
        let out = gold_silhouette(img(2, 1, vec![px(0, 0, 0, 255), px(0, 0, 0, 0)]));
        assert_eq!(out.pixels[0].to_srgba_unmultiplied(), [0xFF, 0xAE, 0x00, 255]);
        assert_eq!(out.pixels[1].a(), 0);
        let out = gold_silhouette(img(2, 1, vec![px(60, 160, 255, 255), px(0, 0, 0, 0)]));
        assert_eq!(out.pixels[0].to_srgba_unmultiplied(), [0xFF, 0xAE, 0x00, 255]);
        // a solid square: a white mark on black becomes a gold mark, the black see-through
        let k = px(0, 0, 0, 255);
        let mut p = vec![k; 9];
        p[4] = px(255, 255, 255, 255);
        let out = gold_silhouette(img(3, 3, p));
        assert_eq!(out.pixels[4].a(), 255);
        assert_eq!(out.pixels[0].a(), 0);
    }
}
