//! The Clear a site tab: paste a survey scan, pick a fleet, see how long it takes to clear.

use eframe::egui::{self, Align, CursorIcon, Layout, RichText, Sense, Stroke, Ui, vec2};
use tetherworks_core::dogma::DogmaData;
use tetherworks_core::shared::Shared;
use tetherworks_core::theme::*;
use tetherworks_core::widgets::*;

use crate::board::{hm, panel, panel_min, pilots, row};
use crate::fits::Role;
use crate::site::{self, Scan, SiteResult};
use crate::{FleetTool, Tab, role_colour};

const LEFT_W: f32 = 360.0;
/// Room left for a floating scroll bar so it doesn't cover what's under it.
const SCROLL_ROOM: f32 = 14.0;
/// Cached site results kept at once (one per fleet looked at).
const KEEP: usize = 8;

/// "1.23M", "45.0M", "379K".
fn isk(v: f64) -> String {
    if v >= 1e9 {
        format!("{:.2}B", v / 1e9)
    } else if v >= 1e6 {
        format!("{:.2}M", v / 1e6)
    } else {
        format!("{:.0}K", v / 1e3)
    }
}

fn dist(m: f64) -> String {
    if m >= 1.0e9 {
        format!("{:.1} AU", m / 149_597_870_700.0)
    } else if m >= 10_000.0 {
        format!("{} km", thousands((m / 1000.0).round() as u64))
    } else {
        format!("{} m", thousands(m.round() as u64))
    }
}

/// Longer than this (about 14 months) is shown as "A while": usually a mistyped scan.
const A_WHILE_HOURS: f64 = 10_000.0;

fn time(h: Option<f64>) -> String {
    match h {
        Some(h) if !h.is_finite() || h >= A_WHILE_HOURS => "A while".into(),
        Some(h) if h * 3600.0 < 1.0 => "<1s".into(),
        Some(h) if h * 60.0 < 1.0 => format!("{:.0}s", h * 3600.0),
        Some(h) => hm(h),
        None => "—".into(),
    }
}

impl FleetTool {
    /// The scan, read once per change of text.
    fn scan(&mut self, d: &DogmaData) -> Scan {
        if self.site_scan.as_ref().is_none_or(|(t, _)| *t != self.site.text) {
            self.site_scan = Some((self.site.text.clone(), site::parse(d, &self.site.text)));
        }
        self.site_scan.as_ref().map(|(_, s)| s.clone()).unwrap_or_default()
    }

    /// The scan cleared by a fleet, cached.
    pub(crate) fn site_result(&mut self, d: &DogmaData, sh: &Shared, fleet: u64) -> Option<(Scan, SiteResult)> {
        let scan = self.scan(d);
        if scan.rocks.is_empty() {
            return None;
        }
        let f = self.fleets.iter().find(|f| f.id == fleet)?.clone();
        let key = format!(
            "{}|{}",
            self.fleet_key(sh, &f),
            self.site.text.len() ^ self.site.text.bytes().fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize))
        );
        if let Some((_, r)) = self.site_cache.iter().find(|(k, _)| *k == key) {
            return Some((scan, r.clone()));
        }
        let pilot = pilots(d, sh, &self.hypos);
        let r = site::clear(d, &scan, &f, &self.fits, &pilot);
        if self.site_cache.len() >= KEEP {
            self.site_cache.remove(0);
        }
        self.site_cache.push((key, r.clone()));
        Some((scan, r))
    }

    /// The Fleets page's way in: the last scan and this fleet's time on it.
    pub(crate) fn site_link(&mut self, ui: &mut Ui, sh: &Shared, d: &DogmaData, fi: usize) {
        let fid = self.fleets[fi].id;
        let text = match self.site_result(d, sh, fid) {
            Some((_, r)) if r.ores.iter().all(|o| o.hours.is_none()) => format!("last scan: {} units · this fleet can't mine any of it", thousands(r.units)),
            Some((_, r)) if !r.hours.is_finite() || r.hours >= A_WHILE_HOURS => format!("last scan: {} units · a while with this fleet", thousands(r.units)),
            Some((_, r)) => format!("last scan: {} units · about {} with this fleet", thousands(r.units), time(Some(r.hours))),
            None => "paste a survey scan to see how long this fleet takes".into(),
        };
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
        let p = ui.painter();
        shape(p, rect, 12.0, CUT_SMALL, CHARCOAL, Stroke::new(1.0, if resp.hovered() { GOLD_PALE } else { BORDER }));
        p.text(rect.left_top() + vec2(16.0, 16.0), egui::Align2::LEFT_CENTER, "Clear a site ›", font_bold(13.5), GOLD_PALE);
        p.text(rect.left_top() + vec2(16.0, 35.0), egui::Align2::LEFT_CENTER, elide(p, &text, font(11.5), rect.width() - 28.0), font(11.5), MUTED);
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            self.tab = Tab::Clear;
            self.site.fleet = Some(fid);
            self.site_changed = true;
            self.settings_dirty = true;
        }
    }

    pub(crate) fn site_tab(&mut self, ui: &mut Ui, sh: &mut Shared, d: &DogmaData) {
        if self.site.fleet.is_none_or(|id| !self.fleets.iter().any(|f| f.id == id)) {
            self.site.fleet = self.fleet_sel.or_else(|| self.fleets.first().map(|f| f.id));
        }
        let h = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(vec2(LEFT_W, h), Layout::top_down(Align::Min), |ui| {
                ui.set_width(LEFT_W);
                egui::ScrollArea::vertical().id_salt("site_left").auto_shrink([false, false]).show(ui, |ui| self.site_left(ui, sh, d));
            });
            ui.add_space(18.0);
            ui.allocate_ui_with_layout(vec2(ui.available_width(), h), Layout::top_down(Align::Min), |ui| self.site_right(ui, sh, d));
        });
    }

    fn site_left(&mut self, ui: &mut Ui, sh: &Shared, d: &DogmaData) {
        // keep clear of the scroll bar, which floats over the right edge
        ui.set_max_width(ui.available_width() - SCROLL_ROOM);
        ui.label(RichText::new("Survey scanner results: select all, copy, paste here").font(font(12.0)).color(MUTED));
        ui.add_space(4.0);
        // one rock per line: long lines scroll sideways rather than wrap
        let text = &mut self.site.text;
        let mut changed = false;
        egui::Frame::new().stroke(Stroke::new(1.0, BORDER)).corner_radius(frame_radius(6)).show(ui, |ui| {
            egui::ScrollArea::both().id_salt("site_paste").max_height(300.0).min_scrolled_height(300.0).auto_shrink([false, false]).show(ui, |ui| {
                let mut no_wrap = |ui: &Ui, buf: &dyn egui::TextBuffer, _wrap: f32| {
                    let mut job = egui::text::LayoutJob::simple(buf.as_str().to_owned(), egui::FontId::monospace(12.5), TEXT, f32::INFINITY);
                    job.keep_trailing_whitespace = true;
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let r = ui.add(
                    egui::TextEdit::multiline(text)
                        .layouter(&mut no_wrap)
                        .font(egui::TextStyle::Monospace)
                        .desired_rows(16)
                        .desired_width(760.0)
                        .hint_text("Jaspet\t1,192\t2,384 m3\t379,000.00 ISK\t26 km\n…"),
                );
                changed = r.changed();
            });
        });
        if changed {
            self.site_changed = true;
        }
        let scan = self.scan(d);
        ui.add_space(6.0);
        if scan.lines > 0 {
            let mut ores: Vec<String> = vec![];
            for rock in &scan.rocks {
                let n = d.name(rock.ore);
                if !ores.contains(&n) {
                    ores.push(n);
                }
            }
            let read = scan.rocks.len();
            ui.label(RichText::new(format!("{read} of {} lines read · {}", scan.lines, ores.join(", "))).font(font(12.5)).color(if read == scan.lines {
                SUCCESS
            } else {
                GOLD_PALE
            }));
            if !scan.unknown.is_empty() {
                ui.label(RichText::new("Not an ore, ice or gas in the game data, so left out:").font(font(12.0)).color(ATTENTION));
                for l in scan.unknown.iter().take(8) {
                    ui.label(RichText::new(format!("   {}", l.replace('\t', "  "))).font(egui::FontId::monospace(11.5)).color(ATTENTION));
                }
                if scan.unknown.len() > 8 {
                    ui.label(RichText::new(format!("   … and {} more", scan.unknown.len() - 8)).font(font(11.5)).color(ATTENTION));
                }
            }
        }
        ui.add_space(12.0);
        ui.label(RichText::new("Fleet").font(font(12.0)).color(MUTED));
        let shown = self.site.fleet.and_then(|id| self.fleets.iter().find(|f| f.id == id)).map_or_else(|| "Pick a fleet…".to_string(), |f| f.name.clone());
        let mut pick = self.site.fleet;
        egui::ComboBox::from_id_salt("site_fleet").width(ui.available_width()).selected_text(shown).show_ui(ui, |ui| {
            for f in &self.fleets {
                ui.selectable_value(&mut pick, Some(f.id), format!("{} · {} ships", f.name, f.ships.len()));
            }
        });
        if pick != self.site.fleet {
            self.site.fleet = pick;
            self.site_changed = true;
        }
        if self.fleets.is_empty() {
            ui.label(RichText::new("No fleets yet: make one on the Fleets tab.").font(font(12.0)).color(ATTENTION));
            return;
        }
        ui.add_space(10.0);
        let Some(fid) = self.site.fleet else { return };
        let Some((_, res)) = self.site_result(d, sh, fid) else { return };
        let Some(f) = self.fleets.iter().find(|f| f.id == fid).cloned() else { return };
        let main = res.ores.first().cloned();
        // the fleet's rate on the ore, ice and gas in the scan: one line each, m³ leaving the rocks
        // per hour across everything of that kind it can mine
        use crate::fleets::{Kind, target_kind};
        // (label, (mined m³/h, residue m³/h) or None when it can mine none of that kind, partly)
        type KindRate = (&'static str, Option<(f64, f64)>, bool);
        let mut kinds: Vec<KindRate> = vec![];
        for (kind, label) in [(Kind::Ore, "Ore"), (Kind::Ice, "Ice"), (Kind::Gas, "Gas")] {
            let of_kind: Vec<&site::OreLine> = res.ores.iter().filter(|o| target_kind(d, o.ore) == kind).collect();
            if of_kind.is_empty() {
                continue;
            }
            let mined: Vec<&&site::OreLine> = of_kind.iter().filter(|o| o.hours.is_some()).collect();
            let hours: f64 = mined.iter().filter_map(|o| o.hours).sum();
            // each ore's m³ splits between mined and residue in its own proportion
            let share = |o: &site::OreLine, part: f64| if o.depletion() > 0.0 { o.m3 * part / o.depletion() } else { 0.0 };
            let m3_mined: f64 = mined.iter().map(|o| share(o, o.mined_h)).sum();
            let m3_lost: f64 = mined.iter().map(|o| share(o, o.wasted_h)).sum();
            let partly = !mined.is_empty() && mined.len() < of_kind.len();
            if mined.is_empty() || hours <= 0.0 {
                kinds.push((label, None, false));
            } else {
                kinds.push((label, Some((m3_mined / hours, m3_lost / hours)), partly));
            }
        }
        if !kinds.is_empty() {
            panel(ui, |ui| {
                ui.label(RichText::new("Fleet rate").font(font_bold(13.5)));
                ui.label(RichText::new("m³ leaving the rocks each hour, mined plus residue").font(font(11.5)).color(MUTED));
                for (label, rate, partly) in &kinds {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.label(RichText::new(format!("{label}:")).color(TEXT));
                        match rate {
                            Some((mined, lost)) => {
                                ui.label(RichText::new(thousands(mined.round() as u64)).color(GOLD)).on_hover_text("mined");
                                ui.label(RichText::new("+").color(MUTED));
                                ui.label(RichText::new(thousands(lost.round() as u64)).color(ATTENTION)).on_hover_text("lost to residue");
                            }
                            None => {
                                ui.label(RichText::new("can't mine").color(ATTENTION));
                            }
                        }
                        if *partly {
                            ui.label(RichText::new("· some can't be mined").font(font(11.5)).color(ATTENTION));
                        }
                    });
                }
            });
            ui.add_space(10.0);
        }
        panel(ui, |ui| {
            ui.label(RichText::new("Who's mining").font(font_bold(13.5)));
            let Some(main) = &main else { return };
            ui.label(RichText::new(format!("Rates on {}, the biggest ore here", d.name(main.ore))).font(font(11.5)).color(MUTED));
            for (k, s) in f.ships.iter().enumerate() {
                let fit = s.fit.and_then(|id| self.fits.iter().find(|x| x.id == id));
                let Some(fit) = fit else { continue };
                let role = fit.role(d);
                let name = crate::board::pilot_name(&sh.accounts, &self.hypos, s.pilot);
                let left = format!("{name} · {}", d.name(fit.fit.ship));
                let (right, col) = if main.cant.contains(&k) {
                    (format!("can't mine {}", d.name(main.ore)), ATTENTION)
                } else if matches!(role, Role::Miner | Role::Booster) && main.ship_m3h.get(k).is_some_and(|v| *v > 0.0) {
                    (format!("{} m³/h", thousands(main.ship_m3h[k].round() as u64)), GOLD_PALE)
                } else {
                    (role.label().to_lowercase(), role_colour(role))
                };
                row(ui, &left, &right, col);
                if let Some(Some(c)) = main.crystals.get(k) {
                    ui.label(RichText::new(format!("   {}", d.name(*c))).font(font(11.0)).color(MUTED));
                }
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new("Each ore is worked out on its own, with the crystal for it. Crystal tech and type, and burst charges, are set per ship on the fleet board.")
                    .font(font(11.5))
                    .color(MUTED),
            );
        });
    }

    fn site_right(&mut self, ui: &mut Ui, sh: &Shared, d: &DogmaData) {
        let scan = self.scan(d);
        if scan.rocks.is_empty() {
            ui.add_space(60.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Paste a survey scan").font(font_bold(16.0)));
                ui.label(RichText::new("In space, run your survey scanner, select all results, copy and paste them on the left.").color(MUTED));
            });
            return;
        }
        let Some(fid) = self.site.fleet else { return };
        let Some((_, r)) = self.site_result(d, sh, fid) else { return };
        let fleet = self.fleets.iter().find(|f| f.id == fid).cloned();
        let fname = fleet.as_ref().map_or(String::new(), |f| f.name.clone());
        // three cards across, all as tall as the tallest (measured last frame)
        let gap = ui.spacing().item_spacing.x;
        let w = ((ui.available_width() - 2.0 * gap) / 3.0).max(200.0);
        let tall_id = egui::Id::unique("site_cards_height");
        let tall: f32 = ui.ctx().data(|m| m.get_temp(tall_id)).unwrap_or(0.0);
        let mut needed: [f32; 3] = [0.0; 3];
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(vec2(w * 1.2, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(w * 1.2);
                needed[0] = panel_min(ui, tall, |ui| {
                    ui.label(RichText::new(format!("Time to clear with {fname}")).font(font(12.0)).color(MUTED));
                    if r.ores.iter().all(|o| o.hours.is_none()) {
                        ui.label(RichText::new("\u{221e}").font(font_bold(40.0)).color(GOLD));
                        ui.label(RichText::new(format!("The end of time itself: {fname} can't mine anything in this scan.")).font(font(11.5)).color(ATTENTION));
                        return;
                    }
                    ui.label(RichText::new(time(Some(r.hours))).font(font_bold(40.0)).color(GOLD));
                    ui.label(RichText::new("Best case: every ship mining all the time, no time moving between rocks.").font(font(11.0)).color(MISSING));
                    if r.missing {
                        ui.label(RichText::new("Some ore here can't be mined by this fleet: not counted.").font(font(11.5)).color(ATTENTION));
                    }
                });
            });
            ui.allocate_ui_with_layout(vec2(w * 0.8, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(w * 0.8);
                needed[1] = panel_min(ui, tall, |ui| {
                    ui.label(RichText::new("On the scan").font(font(12.0)).color(MUTED));
                    ui.label(RichText::new(format!("{} units", thousands(r.units))).font(font_bold(20.0)));
                    ui.label(format!("{} m³ · {} rocks", thousands(r.m3.round() as u64), scan.rocks.len()));
                    ui.label(RichText::new(format!("Scanner value {} ISK (info only)", isk(r.isk))).font(font(12.0)).color(MUTED));
                });
            });
            ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(w);
                needed[2] = panel_min(ui, tall, |ui| {
                    ui.label(RichText::new("Hauler loads").font(font(12.0)).color(MUTED));
                    match (r.loads(r.hauled_m3), r.loads(r.m3)) {
                        (Some(c), Some(raw)) => {
                            let loads = |n: u64| if n == 1 { "Fits in 1 load".to_string() } else { format!("{n} loads") };
                            if r.compressing {
                                ui.label(RichText::new(loads(c)).font(font_bold(20.0)).color(SUCCESS));
                                ui.label(RichText::new(format!("compressed: {} m³", thousands(r.hauled_m3.round() as u64))).font(font(12.0)).color(SUCCESS));
                                ui.label(RichText::new(format!("{} uncompressed", loads(raw).to_lowercase())).font(font(12.0)));
                            } else {
                                ui.label(RichText::new(loads(raw)).font(font_bold(20.0)));
                                ui.label(RichText::new("No compressor for this ore (with its industrial core on)").font(font(11.5)).color(MUTED));
                            }
                            let names: Vec<String> = r
                                .storage
                                .iter()
                                .map(|(i, l, m3)| {
                                    let hull = fleet
                                        .as_ref()
                                        .and_then(|f| f.ships.get(*i))
                                        .and_then(|s| s.fit)
                                        .and_then(|id| self.fits.iter().find(|x| x.id == id))
                                        .map_or(String::new(), |x| d.name(x.fit.ship));
                                    format!("{hull} {} {} m³", l.to_lowercase(), thousands(m3.round() as u64))
                                })
                                .collect();
                            ui.label(RichText::new(names.join(" · ")).font(font(11.0)).color(MUTED));
                        }
                        _ => {
                            ui.label(RichText::new("No holds in the fleet").font(font_bold(16.0)).color(MUTED));
                            ui.label(
                                RichText::new("Haulers' chosen holds and boosters' fleet hangars and ore holds are counted.").font(font(11.5)).color(MUTED),
                            );
                        }
                    }
                });
            });
        });
        let most = needed.iter().copied().fold(0.0, f32::max);
        if (most - tall).abs() > 0.5 {
            ui.ctx().data_mut(|m| m.insert_temp(tall_id, most));
            ui.ctx().request_repaint();
        }
        // per ore
        panel(ui, |ui| {
            egui::Grid::new("site_ores").num_columns(6).striped(true).spacing(vec2(18.0, 6.0)).show(ui, |ui| {
                for h in ["Ore", "Rocks", "Units", "m³", "ISK", "Fleet time"] {
                    ui.label(RichText::new(h).font(font(12.0)).color(MUTED));
                }
                ui.end_row();
                for o in &r.ores {
                    ui.label(RichText::new(d.name(o.ore)).font(font_bold(13.0)));
                    ui.label(o.rocks.to_string());
                    ui.label(thousands(o.units));
                    ui.label(thousands(o.m3.round() as u64));
                    ui.label(isk(o.isk));
                    if o.hours.is_some() {
                        ui.label(RichText::new(time(o.hours)).color(GOLD_PALE));
                    } else {
                        ui.label(RichText::new("can't mine").color(ATTENTION));
                    }
                    ui.end_row();
                }
            });
        });
        // rocks, nearest first
        let mut rocks = scan.rocks.clone();
        rocks.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        let rate = |ore: u32| r.ores.iter().find(|o| o.ore == ore).map(|o| o.depletion()).filter(|v| *v > 0.0);
        card_frame(ui, CHARCOAL, Stroke::new(1.0, BORDER), egui::Margin::symmetric(16, 12), 0.0, |ui| {
            ui.set_width(ui.available_width());
            let cols = [0.30, 0.13, 0.14, 0.15, 0.13, 0.15];
            // six cells, the gaps between them and room for the list's scroll bar
            let w = ui.available_width() - 5.0 * ui.spacing().item_spacing.x - SCROLL_ROOM;
            ui.horizontal(|ui| {
                for (k, (h, c)) in ["Rock (nearest first)", "Distance", "Units", "m³", "ISK", "Fleet time"].iter().zip(cols).enumerate() {
                    cell(ui, w * c, RichText::new(*h).font(font(12.0)).color(MUTED), k > 0);
                }
            });
            ui.separator();
            egui::ScrollArea::vertical().id_salt("site_rocks").auto_shrink([false, false]).show(ui, |ui| {
                for rock in &rocks {
                    ui.horizontal(|ui| {
                        let cells = [
                            (d.name(rock.ore), TEXT),
                            (dist(rock.distance), TEXT),
                            (thousands(rock.units), TEXT),
                            (thousands(rock.m3.round() as u64), TEXT),
                            (isk(rock.isk), MUTED),
                            (time(rate(rock.ore).map(|v| rock.m3 / v)), GOLD_PALE),
                        ];
                        for (k, ((t, col), c)) in cells.into_iter().zip(cols).enumerate() {
                            cell(ui, w * c, RichText::new(t).font(font(12.5)).color(col), k > 0);
                        }
                    });
                }
            });
        });
    }
}

/// A table cell of a fixed width: text on the left, or on the right for numbers.
fn cell(ui: &mut Ui, w: f32, text: RichText, right: bool) {
    let layout = if right { Layout::right_to_left(Align::Center) } else { Layout::left_to_right(Align::Center) };
    ui.allocate_ui_with_layout(vec2(w, 20.0), layout, |ui| {
        ui.set_width(w);
        ui.add(egui::Label::new(text).truncate());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_well() {
        assert_eq!(time(None), "\u{2014}");
        assert_eq!(time(Some(0.1 / 3600.0)), "<1s");
        assert_eq!(time(Some(30.0 / 3600.0)), "30s");
        assert_eq!(time(Some(2.0e12)), "A while", "a mistyped scan");
        assert_eq!(time(Some(f64::INFINITY)), "A while");
    }
}
