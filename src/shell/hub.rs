//! The hub: a tile per tool (live stats on built tools, "Coming soon" on planned ones) and the
//! EVE characters every tool shares.

use serde::{Deserialize, Serialize};
use tetherworks_core::esi;
use tetherworks_core::gamedata as data;
use tetherworks_core::icons::{Icons, origin};
use tetherworks_core::shared::Shared;
use tetherworks_core::theme::*;
use tetherworks_core::widgets::*;
use tetherworks_core::tool::{Icon, Stage, Summary, Tone, Tool, dev_only, stage, usable};
use eframe::egui::{self, Align2, Color32, CursorIcon, Pos2, Rect, Sense, Stroke, TextureHandle, Ui, Vec2, pos2, vec2};

/// Tools that aren't built yet, shown on the hub as "Coming soon".
pub struct Planned {
    pub name: &'static str,
    pub tagline: &'static str,
    pub blurb: [&'static str; 2],
    pub icon: Icon,
}

pub const PLANNED: [Planned; 2] = [
    Planned {
        name: "NPC Market",
        tagline: "Everything NPCs sell, in every region",
        blurb: ["Browse NPC-sold items and blueprints across all regions.", "Live NPC prices, sellers and the nearest station."],
        icon: Icon::Market,
    },
    Planned {
        name: "Hoarder's Vault",
        tagline: "Revel in riches",
        blurb: ["See your stockpiled ore and what its minerals are worth.", "Count the ships your blueprints can build from it."],
        icon: Icon::Vault,
    },
];

const TILE_H: f32 = 236.0;
const TILE_GAP: f32 = 14.0;
const TILE_MAX_W: f32 = 340.0;
const TILE_MIN_W: f32 = 250.0;
const ICON: f32 = 46.0;

/// Draws the hub. Returns the index of a tool to open, if one was clicked.
pub fn show(ui: &mut Ui, sh: &mut Shared, tools: &[Box<dyn Tool>], state: &mut HubState) -> Option<usize> {
    state.icons.poll(ui.ctx());
    let mut open = None;
    egui::CentralPanel::default_margins()
        .frame(egui::Frame::new().fill(GROUND).inner_margin(egui::Margin { left: 16, right: 16, top: 6, bottom: 0 }))
        .show(ui, |ui| {
            sh.rename_notice(ui);
            sh.update_banner(ui);
            donate_note(ui);
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 16, bottom: 24 }).show(ui, |ui| {
                    header(ui);
                    section_label(ui, "TOOLS");
                    open = tiles(ui, sh, tools);
                    ui.add_space(26.0);
                    characters_label(ui, sh);
                    characters(ui, sh, state.test);
                    ui.add_space(26.0);
                    section_label(ui, "LINKS");
                    links(ui, sh, state);
                });
            });
        });
    open
}

/// A small line pinned to the bottom of the hub, asking for ISK donations.
fn donate_note(ui: &mut Ui) {
    egui::Panel::bottom("hub_donate").resizable(false).show_separator_line(false).frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 10))).show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.horizontal(|ui| {
                let f = font(11.5);
                let parts = [("If you find Tetherworks helpful, consider donating ISK to ", MUTED), ("Unanimus", GOLD_PALE), (" in game. o7", MUTED)];
                let w: f32 = parts.iter().map(|(t, c)| ui.painter().layout_no_wrap(t.to_string(), f.clone(), *c).size().x).sum();
                ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                ui.spacing_mut().item_spacing.x = 0.0;
                for (t, c) in parts {
                    ui.label(egui::RichText::new(t).font(f.clone()).color(c));
                }
            });
        });
    });
}

fn header(ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(data::APP_NAME).font(font_bold(26.0)));
        ui.add_space(10.0);
        ui.label(egui::RichText::new(data::APP_TAGLINE).color(MUTED));
    });
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    paint_divider(ui.painter(), r.left(), r.right(), r.top() + 13.0);
}

fn section_label(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).font(font_bold(11.0)).color(MUTED));
    ui.add_space(6.0);
}

// ------------------------------------------------------------------ tiles
fn tiles(ui: &mut Ui, sh: &mut Shared, tools: &[Box<dyn Tool>]) -> Option<usize> {
    let count = tools.len() + PLANNED.len();
    let avail = ui.available_width();
    let cols = (((avail + TILE_GAP) / (TILE_MIN_W + TILE_GAP)).floor() as usize).clamp(1, count);
    let w = ((avail - TILE_GAP * (cols - 1) as f32) / cols as f32).min(TILE_MAX_W);
    let rows = count.div_ceil(cols);
    let (area, _) = ui.allocate_exact_size(vec2(avail, rows as f32 * (TILE_H + TILE_GAP) - TILE_GAP), Sense::hover());
    let at = |i: usize| {
        let (c, r) = (i % cols, i / cols);
        Rect::from_min_size(area.min + vec2(c as f32 * (w + TILE_GAP), r as f32 * (TILE_H + TILE_GAP)), vec2(w, TILE_H))
    };
    let last: Option<String> = sh.settings.get("last_tool");
    let mut open = None;
    for (i, tool) in tools.iter().enumerate() {
        let rect = at(i);
        if !usable(tool.as_ref(), sh) {
            // in development: everyone else sees it coming
            let blurb = ["Being built right now.", "It opens here in a future update."];
            planned_tile(ui.painter(), rect, tool.name(), tool.tagline(), &blurb, tool.icon(), "COMING SOON");
            continue;
        }
        // the developer opens tools still in development (DEV); Beta tools are open to everyone (BETA)
        let chip = if dev_only(tool.as_ref(), sh) {
            Some("DEV")
        } else if stage(tool.as_ref(), sh) == Stage::Beta {
            Some("BETA")
        } else {
            None
        };
        let resp = ui.interact(rect, ui.scope_id().with(("tile", tool.id())), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let icon = tool.icon();
        let is_last = last.as_deref() == Some(tool.id());
        live_tile(ui.painter(), rect, tool.name(), tool.tagline(), icon, &tool.summary(sh), is_last, resp.hovered(), chip);
        if resp.clicked() {
            open = Some(i);
        }
    }
    for (j, p) in PLANNED.iter().enumerate() {
        planned_tile(ui.painter(), at(tools.len() + j), p.name, p.tagline, &p.blurb, p.icon, "COMING SOON");
    }
    open
}

/// Icon, name and tagline across the top of a tile. Returns the y below them.
fn tile_head(p: &egui::Painter, rect: Rect, name: &str, tagline: &str, icon: Icon, dim: f32, chip: Option<&str>) -> f32 {
    let fade = |c: Color32| c.gamma_multiply(dim);
    let icon_r = Rect::from_min_size(rect.min + vec2(16.0, 16.0), Vec2::splat(ICON));
    paint_icon(p, icon_r, icon, dim);
    let tx = icon_r.right() + 14.0;
    let wrap = rect.right() - 14.0 - tx;
    let name_g = p.layout(name.to_string(), font_bold(17.0), fade(TEXT), wrap);
    let tag_g = p.layout(tagline.to_string(), font(12.0), fade(MUTED), wrap);
    let block_h = name_g.size().y + 3.0 + tag_g.size().y;
    let top = (icon_r.center().y - block_h / 2.0).max(rect.top() + 12.0);
    let name_h = name_g.size().y;
    let name_w = name_g.size().x;
    p.galley(pos2(tx, top), name_g, TEXT);
    if let Some(chip) = chip {
        // BETA / DEV beside the name
        let g = p.layout_no_wrap(chip.to_string(), font_bold(10.0), GROUND);
        let r = Rect::from_min_size(pos2(tx + name_w.min(wrap - g.size().x - 14.0) + 8.0, top + name_h / 2.0 - 9.0), vec2(g.size().x + 12.0, 18.0));
        shape_fill(p, r, 4.0, 4.0, if chip == "BETA" { GOLD } else { MUTED });
        p.galley(r.center() - g.size() / 2.0, g, GROUND);
    }
    let tag_bottom = top + name_h + 3.0 + tag_g.size().y;
    p.galley(pos2(tx, top + name_h + 3.0), tag_g, MUTED);
    tag_bottom.max(icon_r.bottom())
}

fn tile_footer_line(p: &egui::Painter, rect: Rect) -> f32 {
    let y = rect.bottom() - 40.0;
    p.rect_filled(Rect::from_min_size(pos2(rect.left() + 16.0, y), vec2(rect.width() - 32.0, 1.0)), 0, Color32::from_white_alpha(18));
    rect.bottom() - 20.0
}

#[allow(clippy::too_many_arguments)]
fn live_tile(p: &egui::Painter, rect: Rect, name: &str, tagline: &str, icon: Icon, s: &Summary, is_last: bool, hovered: bool, chip: Option<&str>) {
    shape_fill(p, rect, 10.0, CUT, CHARCOAL);
    let head_bottom = tile_head(p, rect, name, tagline, icon, 1.0, chip);
    let body_top = head_bottom + 18.0;
    let mut tx = rect.left() + 16.0;
    if let Some((outer, inner)) = s.dial {
        let c = pos2(rect.left() + 16.0 + DIAL_R + 3.0, body_top + DIAL_R + 3.0);
        paint_dial(p, c, outer, inner, outer >= 1.0);
        tx = c.x + DIAL_R + 18.0;
    }
    let line_h = 21.0;
    let lines_top = if s.dial.is_some() { body_top + DIAL_R + 3.0 - line_h * s.lines.len() as f32 / 2.0 } else { body_top };
    for (k, line) in s.lines.iter().enumerate() {
        let mut x = tx;
        let y = lines_top + line_h * (k as f32 + 0.5);
        for (text, tone) in line {
            let (f, c) = match tone {
                Tone::Muted => (font(12.5), MUTED),
                Tone::Bold => (font_bold(12.5), TEXT),
                Tone::Gold => (font(12.5), GOLD),
                Tone::Pale => (font_bold(12.5), GOLD_PALE),
            };
            x = p.text(pos2(x, y), Align2::LEFT_CENTER, text, f, c).right();
        }
    }
    let fy = tile_footer_line(p, rect);
    if is_last {
        p.text(pos2(rect.left() + 16.0, fy), Align2::LEFT_CENTER, "LAST USED", font_bold(11.0), GOLD_PALE);
    }
    p.text(pos2(rect.right() - 16.0, fy), Align2::RIGHT_CENTER, "Open ›", font_bold(12.5), GOLD);
    let (width, color) = if hovered { (2.0, GOLD) } else { (1.2, pale_gold_a(115)) };
    shape_stroke(p, rect, 10.0, CUT, Stroke::new(width, color));
}

fn planned_tile(p: &egui::Painter, rect: Rect, name: &str, tagline: &str, blurb: &[&str; 2], icon: Icon, label: &str) {
    const DIM: f32 = 0.45;
    shape_fill(p, rect, 10.0, CUT, CHARCOAL);
    let head_bottom = tile_head(p, rect, name, tagline, icon, DIM, None);
    let mut y = head_bottom + 18.0;
    let wrap = rect.width() - 32.0;
    for line in blurb {
        let g = p.layout(line.to_string(), font(12.5), MUTED.gamma_multiply(DIM), wrap);
        let h = g.size().y;
        p.galley(pos2(rect.left() + 16.0, y), g, MUTED);
        y += h + 2.0;
    }
    let fy = tile_footer_line(p, rect);
    p.text(pos2(rect.left() + 16.0, fy), Align2::LEFT_CENTER, "In development", font(12.0), MUTED);
    // "COMING SOON" label with a thin outline
    let g = p.layout_no_wrap(label.to_string(), font_bold(10.5), GOLD_PALE);
    let lr = Rect::from_min_size(pos2(rect.right() - 16.0 - g.size().x - 16.0, fy - 10.0), vec2(g.size().x + 16.0, 20.0));
    shape_stroke(p, lr, 4.0, 4.0, Stroke::new(1.0, pale_gold_a(110)));
    p.galley(lr.center() - g.size() / 2.0, g, GOLD_PALE);
    shape_stroke(p, rect, 10.0, CUT, Stroke::new(1.2, BORDER));
}

/// Simple line-art icons for the tools, designed on a 48-unit square.
fn paint_icon(p: &egui::Painter, r: Rect, icon: Icon, dim: f32) {
    let k = r.width() / 48.0;
    let at = |x: f32, y: f32| r.min + vec2(x * k, y * k);
    let pale = Stroke::new(2.2, GOLD_PALE.gamma_multiply(dim));
    let faint = Stroke::new(2.2, GOLD_PALE.gamma_multiply(dim * 0.5));
    let gold = Stroke::new(2.2, GOLD.gamma_multiply(dim));
    match icon {
        Icon::Blueprint => {
            for v in [18.0, 30.0] {
                p.line_segment([at(6.0, v), at(42.0, v)], faint);
                p.line_segment([at(v, 6.0), at(v, 42.0)], faint);
            }
            p.rect_stroke(Rect::from_min_max(at(6.0, 6.0), at(42.0, 42.0)), 0.0, pale, egui::StrokeKind::Middle);
            p.line(vec![at(12.0, 36.0), at(22.0, 24.0), at(28.0, 31.0), at(36.0, 21.0)], gold);
        }
        Icon::Industry => {
            p.circle_stroke(at(24.0, 24.0), 7.0 * k, pale);
            p.circle_stroke(at(24.0, 24.0), 14.0 * k, faint);
            for i in 0..8 {
                let d = Vec2::angled(i as f32 * std::f32::consts::FRAC_PI_4);
                let c = at(24.0, 24.0);
                p.line_segment([c + d * 13.0 * k, c + d * 19.0 * k], pale);
            }
        }
        Icon::Planet => {
            p.circle_stroke(at(24.0, 24.0), 12.0 * k, pale);
            let tilt = (-18f32).to_radians();
            let ring: Vec<Pos2> = (0..=48)
                .map(|i| {
                    let t = i as f32 / 48.0 * std::f32::consts::TAU;
                    let (x, y) = (21.0 * t.cos(), 7.0 * t.sin());
                    at(24.0 + x * tilt.cos() - y * tilt.sin(), 24.0 + x * tilt.sin() + y * tilt.cos())
                })
                .collect();
            p.line(ring, faint);
            p.circle_filled(at(38.0, 12.0), 2.4 * k, GOLD.gamma_multiply(dim));
        }
        Icon::Mining => {
            for (x, y) in [(6.0, 10.0), (6.0, 22.0), (12.0, 6.0)] {
                p.line_segment([at(x, y), at(29.0, 27.0)], Stroke::new(2.2, GOLD.gamma_multiply(dim * 0.75)));
            }
            let rock = [(30.0, 26.0), (37.0, 23.0), (43.0, 27.0), (44.0, 35.0), (38.0, 40.0), (30.0, 39.0), (27.0, 32.0)];
            let mut pts: Vec<Pos2> = rock.iter().map(|&(x, y)| at(x, y)).collect();
            pts.push(pts[0]);
            p.line(pts, pale);
        }
        Icon::Market => {
            // awning, scalloped edge, posts and counter, and a gold price tag
            p.line(vec![at(10.0, 8.0), at(38.0, 8.0), at(42.0, 16.0), at(6.0, 16.0), at(10.0, 8.0)], pale);
            let scallops: Vec<Pos2> = (0..=36)
                .map(|i| {
                    let x = 6.0 + i as f32;
                    let t = (x - 6.0) / 6.0 * std::f32::consts::PI;
                    at(x, 16.0 + 2.5 * t.sin().abs())
                })
                .collect();
            p.line(scallops, pale);
            p.line_segment([at(10.0, 20.0), at(10.0, 42.0)], faint);
            p.line_segment([at(38.0, 20.0), at(38.0, 42.0)], faint);
            p.line_segment([at(6.0, 42.0), at(42.0, 42.0)], faint);
            p.line(vec![at(19.0, 27.0), at(27.0, 27.0), at(31.0, 31.5), at(27.0, 36.0), at(19.0, 36.0), at(19.0, 27.0)], gold);
            p.circle_filled(at(22.5, 31.5), 1.6 * k, GOLD.gamma_multiply(dim));
        }
        Icon::Vault => {
            // door, hinges, and a gold wheel handle
            p.rect_stroke(Rect::from_min_max(at(6.0, 6.0), at(42.0, 42.0)), 0.0, pale, egui::StrokeKind::Middle);
            p.line_segment([at(6.0, 14.0), at(10.0, 14.0)], faint);
            p.line_segment([at(6.0, 34.0), at(10.0, 34.0)], faint);
            p.circle_stroke(at(25.0, 24.0), 11.0 * k, faint);
            p.circle_stroke(at(25.0, 24.0), 4.0 * k, gold);
            for (a, b) in [((25.0, 20.0), (25.0, 14.0)), ((25.0, 28.0), (25.0, 34.0)), ((21.0, 24.0), (15.0, 24.0)), ((29.0, 24.0), (35.0, 24.0))] {
                p.line_segment([at(a.0, a.1), at(b.0, b.1)], gold);
            }
        }
    }
}

// ------------------------------------------------------------------ characters
/// Every character chip is this wide, like the link buttons share one width.
const CHAR_W: f32 = 196.0;

#[derive(Clone, Copy, PartialEq)]
enum CharState {
    Ok,
    /// The login lapsed or was revoked: nothing syncs.
    Lapsed,
    /// Syncs, but logged in before some newer permissions were asked for.
    Outdated,
}

fn char_state(a: &esi::Account) -> CharState {
    if a.needs_login {
        CharState::Lapsed
    } else if !a.missing_scopes.is_empty() {
        CharState::Outdated
    } else {
        CharState::Ok
    }
}

/// "EVE CHARACTERS", plus "· N need logging in again" when any do (warning colour if a login
/// lapsed, else gold).
fn characters_label(ui: &mut Ui, sh: &Shared) {
    let states: Vec<CharState> = sh.accounts.iter().map(char_state).collect();
    let n = states.iter().filter(|s| **s != CharState::Ok).count();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.label(egui::RichText::new("EVE CHARACTERS").font(font_bold(11.0)).color(MUTED));
        if n > 0 {
            let color = if states.contains(&CharState::Lapsed) { MISSING_WARN } else { GOLD_PALE };
            let verb = if n == 1 { "needs" } else { "need" };
            ui.label(egui::RichText::new(format!(" \u{b7} {n} {verb} logging in again")).font(font_bold(11.0)).color(color));
        }
    });
    ui.add_space(6.0);
}

fn characters(ui: &mut Ui, sh: &mut Shared, test: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
        let syncing = sh.sync.is_some();
        let synced = if syncing {
            "Syncing\u{2026}".to_string()
        } else if let Some(t) = &sh.last_synced {
            format!("Synced {t}")
        } else {
            "Not synced yet".to_string()
        };
        let mut login = false;
        for a in sh.accounts.iter() {
            let state = char_state(a);
            let status = match state {
                CharState::Lapsed => "Log in again",
                CharState::Outdated => "Outdated scope",
                CharState::Ok => &synced,
            };
            let resp = char_chip(ui, a, state, status, test);
            let resp = resp.on_hover_ui(|ui| char_tooltip(ui, a, state, &synced));
            if state != CharState::Ok && resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                login = true;
            }
        }
        let (add, tip) = if sh.accounts.is_empty() {
            ("+ Log in with EVE", "Log in with EVE to fill in your blueprints from your characters.")
        } else {
            ("+ Add character", "Log in another character with EVE. Characters are shared by all tools.")
        };
        if add_chip_w(ui, add, CHAR_W).on_hover_text(tip).clicked() {
            login = true;
        }
        let note = if sh.accounts.is_empty() {
            "Log in to fill in your blueprints from your characters"
        } else {
            "Shared by all tools"
        };
        ui.label(egui::RichText::new(note).color(MUTED).font(font(12.0)));
        if login {
            sh.start_login();
        }
    });
}

fn char_chip(ui: &mut Ui, a: &esi::Account, state: CharState, status: &str, test: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(CHAR_W, LINK_H), Sense::click());
    let flagged = state != CharState::Ok;
    let hovered = resp.hovered();
    let border = match state {
        _ if flagged && hovered => GOLD_PALE,
        CharState::Lapsed => MISSING_WARN,
        _ => SLOT_BORDER,
    };
    let p = ui.painter();
    shape(p, rect, 8.0, CUT_SMALL, SLOT, Stroke::new(1.2, border));
    let av = Rect::from_min_size(pos2(rect.left() + 8.0, rect.center().y - 14.0), Vec2::splat(28.0));
    let initials: String = a.name.split_whitespace().take(2).filter_map(|w| w.chars().next()).collect();
    shape_fill(p, av, 14.0, 5.0, SLOT_LIT);
    p.text(av.center(), Align2::CENTER_CENTER, initials.to_uppercase(), font_bold(11.0), GOLD_PALE);
    if flagged {
        // "!" badge on the avatar's corner; a lapsed login pulses gently (Animations on).
        let c = pos2(av.right() - 1.0, av.top() + 1.0);
        let pulse = state == CharState::Lapsed && !hovered && animations() && !test;
        let k = if pulse {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
            let t = ui.input(|i| i.time);
            1.0 + 0.09 * (1.0 - (t * std::f64::consts::TAU / 2.4).cos()) as f32
        } else {
            1.0
        };
        let color = if state == CharState::Lapsed { MISSING_WARN } else { GOLD };
        p.circle_filled(c, 9.0 * k, SLOT);
        p.circle_filled(c, 7.0 * k, color);
        p.text(c, Align2::CENTER_CENTER, "!", font_bold(10.0 * k), GROUND);
    }
    let tx = av.right() + 10.0;
    let name_area = Rect::from_min_max(pos2(tx, rect.center().y - 17.0), pos2(rect.right() - 12.0, rect.center().y - 1.0));
    marquee(ui, p, name_area, &a.name, font_bold(12.5), TEXT, SLOT, hovered, resp.id, test);
    let status_color = match state {
        CharState::Lapsed => MISSING_WARN,
        CharState::Outdated => GOLD_PALE,
        CharState::Ok => MUTED,
    };
    p.text(pos2(tx, rect.center().y + 1.0), Align2::LEFT_TOP, status, font(11.0), status_color);
    resp
}

/// The chip's hover: the full name, then how it syncs, or what's wrong and what it affects.
fn char_tooltip(ui: &mut Ui, a: &esi::Account, state: CharState, synced: &str) {
    ui.set_max_width(320.0);
    ui.label(egui::RichText::new(&a.name).font(font_bold(12.5)).color(TEXT));
    let small = |ui: &mut Ui, text: &str, color: Color32| {
        ui.label(egui::RichText::new(text).font(font(12.0)).color(color));
    };
    match state {
        CharState::Lapsed => {
            small(ui, "Login has lapsed, so nothing syncs for this character.", MISSING_WARN);
            small(ui, "Click to log in again.", MUTED);
        }
        CharState::Outdated => {
            small(ui, &with_what(synced, "blueprints"), MUTED);
            ui.add_space(2.0);
            egui::Grid::new(("scopes", a.character_id)).num_columns(2).spacing(vec2(14.0, 2.0)).show(ui, |ui| {
                for scope in &a.missing_scopes {
                    let (perm, tool) = esi::scope_use(scope);
                    ui.label(egui::RichText::new(perm).font(font_bold(12.0)).color(GOLD_PALE));
                    ui.label(egui::RichText::new(tool).font(font(12.0)).color(MUTED));
                    ui.end_row();
                }
            });
            ui.add_space(2.0);
            small(ui, "Click to log in again.", MUTED);
        }
        CharState::Ok => small(ui, &with_what(synced, "blueprints, jobs, skills, PI and implants"), MUTED),
    }
}

/// "Synced 21:42 · blueprints" after a sync; just "Syncing…" / "Not synced yet" otherwise.
fn with_what(synced: &str, what: &str) -> String {
    if synced.starts_with("Synced") { format!("{synced} \u{b7} {what}") } else { synced.to_string() }
}

// ------------------------------------------------------------------ links
/// A button on the hub that opens a website (e.g. Janice), saved in settings.json as `hub_links`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub title: String,
    pub url: String,
    /// Draw the site's icon in Solus Gold (default), else in its own colours.
    #[serde(default = "yes")]
    pub gold: bool,
}

fn yes() -> bool {
    true
}

/// Every link button is the same size, like a character chip.
const LINK_W: f32 = 140.0;
const LINK_H: f32 = 44.0;

pub struct HubState {
    links: Vec<Link>,
    /// Website icons (fetched once, cached in the icons folder; the arrow shows until then).
    icons: Icons,
    dialog: Option<LinkDialog>,
    /// The link being dragged to a new place.
    drag: Option<usize>,
    test: bool,
}

struct LinkDialog {
    /// Editing this link (None = adding).
    editing: Option<usize>,
    title: String,
    url: String,
    gold: bool,
    focus: bool,
}

/// What the user typed as a link, as a web address: "https://" added if there's no scheme.
pub fn normalise_url(url: &str) -> String {
    let u = url.trim();
    if u.is_empty() || u.contains("://") { u.to_string() } else { format!("https://{u}") }
}

/// Looks like a web address: http(s), a host with a dot in it, no spaces.
pub fn valid_url(url: &str) -> bool {
    let u = normalise_url(url);
    !u.contains(char::is_whitespace) && origin(&u).is_some_and(|o| o.split_once("://").is_some_and(|(_, h)| h.contains('.') && !h.starts_with('.') && !h.ends_with('.')))
}

impl HubState {
    pub fn new(sh: &mut Shared) -> Self {
        let saved = sh.settings.get::<Vec<Link>>("hub_links");
        let first_run = saved.is_none();
        // Janice is the example, added on first run only (so removing it sticks)
        let links = saved.unwrap_or_else(|| vec![Link { title: "Janice".into(), url: "https://janice.e-351.com".into(), gold: true }]);
        let state = Self { links, icons: Icons::new(sh.dir.join("icons"), sh.ctx.clone()), dialog: None, drag: None, test: sh.test };
        if first_run && !sh.test {
            state.save(sh);
        }
        state
    }

    fn save(&self, sh: &mut Shared) {
        sh.settings.set("hub_links", &self.links);
        sh.settings.save();
    }
}

fn links(ui: &mut Ui, sh: &mut Shared, st: &mut HubState) {
    let mut open: Option<String> = None;
    let mut edit: Option<usize> = None;
    let mut remove: Option<usize> = None;
    let mut dropped: Option<(usize, usize)> = None;
    let mut rects: Vec<Rect> = Vec::new();
    let mut stopped: Option<usize> = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
        let pointer = ui.input(|i| i.pointer.interact_pos());
        for i in 0..st.links.len() {
            let link = st.links[i].clone();
            let icon = if st.test { None } else { st.icons.site(&link.url, link.gold).cloned() };
            let resp = link_card(ui, &link, icon.as_ref(), st.drag == Some(i), st.test);
            rects.push(resp.rect);
            if resp.drag_started() {
                st.drag = Some(i);
            }
            if resp.drag_stopped() {
                stopped = st.drag.take();
            }
            if resp.clicked() {
                open = Some(link.url.clone());
            }
            let resp = resp.on_hover_text(&link.url);
            resp.context_menu(|ui| {
                if ui.button("Edit…").clicked() {
                    edit = Some(i);
                    ui.close();
                }
                if ui.button(egui::RichText::new("Remove").color(MISSING_WARN)).clicked() {
                    remove = Some(i);
                    ui.close();
                }
            });
        }
        // dropped: once every card's place is known
        if let (Some(from), Some(p)) = (stopped, pointer) {
            dropped = drop_target(&rects, p).map(|to| (from, to));
        }
        if add_chip_w(ui, "+ Add link", LINK_W).clicked() {
            st.dialog = Some(LinkDialog { editing: None, title: String::new(), url: String::new(), gold: true, focus: true });
        }
        if st.links.is_empty() {
            ui.label(egui::RichText::new("Buttons for websites you use, like Janice").color(MUTED).font(font(12.0)));
        }
        // where a dragged link will land
        if let (Some(from), Some(p)) = (st.drag, pointer)
            && let Some(to) = drop_target(&rects, p)
            && to != from
            && to != from + 1
        {
            let x = if to < rects.len() { rects[to].left() - 5.0 } else { rects[rects.len() - 1].right() + 5.0 };
            let r = if to < rects.len() { rects[to] } else { rects[rects.len() - 1] };
            ui.painter().rect_filled(Rect::from_min_max(pos2(x - 1.5, r.top() + 4.0), pos2(x + 1.5, r.bottom() - 4.0)), 1.5, GOLD);
        }
    });
    if st.drag.is_some() && !ui.input(|i| i.pointer.any_down()) {
        st.drag = None;
    }
    if let Some(url) = open {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
    if let Some(i) = edit {
        let l = &st.links[i];
        st.dialog = Some(LinkDialog { editing: Some(i), title: l.title.clone(), url: l.url.clone(), gold: l.gold, focus: true });
    }
    if let Some(i) = remove {
        st.links.remove(i);
        st.save(sh);
    }
    if let Some((from, to)) = dropped
        && to != from
        && to != from + 1
    {
        let l = st.links.remove(from);
        st.links.insert(if to > from { to - 1 } else { to }, l);
        st.save(sh);
    }
    link_dialog(ui.ctx(), sh, st);
}

/// Where a link dropped at `p` goes: the index it's inserted before (len = at the end).
fn drop_target(rects: &[Rect], p: Pos2) -> Option<usize> {
    let (i, r) = rects.iter().enumerate().min_by(|a, b| a.1.distance_to_pos(p).total_cmp(&b.1.distance_to_pos(p)))?;
    Some(if p.x < r.center().x { i } else { i + 1 })
}

fn link_card(ui: &mut Ui, link: &Link, icon: Option<&TextureHandle>, dragging: bool, test: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(LINK_W, LINK_H), Sense::click_and_drag());
    let hovered = resp.hovered() && !dragging;
    let p = ui.painter();
    let bg = if hovered { SLOT_LIT } else { SLOT };
    shape(p, rect, 8.0, CUT_SMALL, bg, Stroke::new(1.2, if hovered { GOLD_PALE } else { SLOT_BORDER }));
    let ir = Rect::from_min_size(pos2(rect.left() + 12.0, rect.center().y - 9.0), Vec2::splat(18.0));
    match icon {
        Some(t) => {
            p.image(t.id(), ir, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
        }
        None => {
            p.text(ir.center(), Align2::CENTER_CENTER, "↗", font_bold(14.0), GOLD);
        }
    }
    let area = Rect::from_min_max(pos2(ir.right() + 9.0, rect.top() + 2.0), pos2(rect.right() - 12.0, rect.bottom() - 2.0));
    let over = marquee(ui, p, area, &link.title, font_bold(12.5), TEXT, bg, hovered, resp.id, test);
    if dragging {
        p.rect_filled(rect, 0.0, Color32::from_black_alpha(140));
    }
    let resp = resp.on_hover_cursor(if dragging { CursorIcon::Grabbing } else { CursorIcon::PointingHand });
    if over && !animations() { resp.on_hover_text(&link.title) } else { resp }
}

fn add_chip_w(ui: &mut Ui, label: &str, w: f32) -> egui::Response {
    let g = ui.painter().layout_no_wrap(label.to_string(), font_bold(12.5), MUTED);
    let (rect, resp) = ui.allocate_exact_size(vec2(w.max(g.size().x + 28.0), LINK_H), Sense::click());
    let color = if resp.hovered() { GOLD_PALE } else { BORDER };
    shape_stroke(ui.painter(), rect, 8.0, CUT_SMALL, Stroke::new(1.2, color));
    ui.painter().galley(rect.center() - g.size() / 2.0, g, if resp.hovered() { TEXT } else { MUTED });
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Add / edit a link: Title and Link, with "https://" added if it's left off.
fn link_dialog(ctx: &egui::Context, sh: &mut Shared, st: &mut HubState) {
    let Some(d) = &mut st.dialog else { return };
    let mut done: Option<bool> = None; // Some(true) = save
    let ok = !d.title.trim().is_empty() && valid_url(&d.url);
    let r = egui::Modal::new(egui::Id::unique("hub_link_dialog")).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.label(egui::RichText::new(if d.editing.is_some() { "Edit link" } else { "Add link" }).font(font_bold(16.0)));
        ui.label(egui::RichText::new("A button on the hub that opens a website in your browser.").color(MUTED).font(font(12.0)));
        ui.add_space(8.0);
        ui.label(egui::RichText::new("Title").color(MUTED).font(font(12.0)));
        let t = ui.add(egui::TextEdit::singleline(&mut d.title).hint_text("e.g. Janice").desired_width(f32::INFINITY));
        if d.focus {
            t.request_focus();
            d.focus = false;
        }
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Link").color(MUTED).font(font(12.0)));
        let u = ui.add(egui::TextEdit::singleline(&mut d.url).hint_text("e.g. https://janice.e-351.com").desired_width(f32::INFINITY));
        let bad = !d.url.trim().is_empty() && !valid_url(&d.url);
        ui.label(egui::RichText::new(if bad { "That doesn't look like a web address." } else { " " }).color(MISSING_WARN).font(font(11.5)));
        ui.checkbox(&mut d.gold, "Show the site's icon in Solus Gold").on_hover_text("Untick to show the icon in the site's own colours");
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let label = if d.editing.is_some() { "Save" } else { "Add" };
            if ui.add_enabled_ui(ok, |ui| shaped_button(ui, label, true, 28.0)).inner.clicked() {
                done = Some(true);
            }
            if shaped_button(ui, "Cancel", false, 28.0).clicked() {
                done = Some(false);
            }
        });
        if ok && (t.lost_focus() || u.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            done = Some(true);
        }
    });
    if r.should_close() && done.is_none() {
        done = Some(false);
    }
    match done {
        Some(true) => {
            let link = Link { title: d.title.trim().to_string(), url: normalise_url(&d.url), gold: d.gold };
            match d.editing {
                Some(i) if i < st.links.len() => st.links[i] = link,
                _ => st.links.push(link),
            }
            st.dialog = None;
            st.save(sh);
        }
        Some(false) => st.dialog = None,
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_addresses() {
        assert_eq!(normalise_url(" janice.e-351.com "), "https://janice.e-351.com");
        assert_eq!(normalise_url("http://x.y/z"), "http://x.y/z");
        assert!(valid_url("janice.e-351.com"));
        assert!(valid_url("https://evemaps.dotlan.net/map"));
        assert!(!valid_url("adam4eve"));
        assert!(!valid_url("not a url.com"));
        assert!(!valid_url("ftp://files.example.com"));
    }

    #[test]
    fn dropping_links() {
        let rects: Vec<Rect> = (0..3).map(|i| Rect::from_min_size(pos2(i as f32 * 150.0, 0.0), vec2(140.0, 44.0))).collect();
        assert_eq!(drop_target(&rects, pos2(10.0, 20.0)), Some(0), "left half of the first: before it");
        assert_eq!(drop_target(&rects, pos2(120.0, 20.0)), Some(1));
        assert_eq!(drop_target(&rects, pos2(440.0, 20.0)), Some(3), "right of the last: at the end");
    }
}
