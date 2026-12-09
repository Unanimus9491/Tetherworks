//! The hypothetical pilot editor: a name and the skills the planner uses, each set with five squares.

use std::collections::BTreeMap;

use eframe::egui::{self, Align, Align2, Layout, RichText, Sense, Stroke, Ui, Vec2, vec2};
use tetherworks_core::dogma::DogmaData;
use tetherworks_core::shared::Shared;
use tetherworks_core::theme::*;
use tetherworks_core::widgets::*;

use crate::FleetTool;
use crate::fits::SavedFit;
use crate::pilots::{self, Hypo};

const DIALOG_W: f32 = 640.0;
const SQ: f32 = 11.0;
const TRAINED: egui::Color32 = egui::Color32::from_rgb(0xcf, 0xc8, 0xbe);
const UNTRAINED_EDGE: egui::Color32 = egui::Color32::from_rgb(0x5a, 0x52, 0x49);

/// A pilot being edited: changes apply on Save.
#[derive(Clone, Debug)]
pub(crate) struct PilotEdit {
    id: u64,
    name: String,
    levels: BTreeMap<u32, u8>,
    /// The skills listed, sorted by group then name.
    skills: Vec<u32>,
    search: String,
    implants: Vec<u32>,
    /// The mining implants each slot can take (only slots that have one).
    slots: BTreeMap<u8, Vec<u32>>,
}

impl PilotEdit {
    pub(crate) fn new(h: &Hypo, d: &DogmaData, fits: &[SavedFit]) -> Self {
        PilotEdit {
            id: h.id,
            name: h.name.clone(),
            levels: h.levels.clone(),
            skills: pilots::planner_skills(d, fits),
            search: String::new(),
            implants: h.implants.clone(),
            slots: pilots::mining_implants(d),
        }
    }

    /// The implant in a slot.
    fn in_slot(&self, slot: u8) -> Option<u32> {
        self.slots.get(&slot).and_then(|list| self.implants.iter().copied().find(|t| list.contains(t)))
    }

    /// Puts an implant in a slot (None empties it).
    fn put(&mut self, slot: u8, implant: Option<u32>) {
        if let Some(list) = self.slots.get(&slot) {
            self.implants.retain(|t| !list.contains(t));
        }
        self.implants.extend(implant);
    }

    fn level(&self, s: u32) -> u8 {
        self.levels.get(&s).copied().unwrap_or(5)
    }

    fn set(&mut self, s: u32, l: u8) {
        if l >= 5 {
            self.levels.remove(&s);
        } else {
            self.levels.insert(s, l);
        }
    }

    fn below_v(&self) -> usize {
        self.levels.values().filter(|l| **l < 5).count()
    }
}

enum Close {
    Cancel,
    Save,
}

impl FleetTool {
    pub(crate) fn pilot_dialog(&mut self, ui: &mut Ui, sh: &Shared, d: &DogmaData) {
        let Some(mut e) = self.pilot_edit.take() else { return };
        let mut close = None;
        let taken = pilots::name_taken(&self.hypos, &e.name, Some(e.id));
        let empty = e.name.trim().is_empty();
        let modal = egui::Modal::new(egui::Id::unique("fleet_pilot_edit")).show(ui.ctx(), |ui| {
            ui.set_width(DIALOG_W);
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 17.0, SUCCESS);
                let initial = e.name.trim().chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
                ui.painter().text(r.center(), Align2::CENTER_CENTER, initial, font_bold(14.0), GROUND);
                ui.label(RichText::new("Hypothetical pilot").font(font_bold(18.0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new("×").font(font_bold(20.0)).color(MUTED)).frame(false)).on_hover_text("Cancel").clicked() {
                        close = Some(Close::Cancel);
                    }
                });
            });
            ui.label(RichText::new("Name").font(font(12.0)).color(MUTED));
            ui.add(egui::TextEdit::singleline(&mut e.name).desired_width(DIALOG_W).font(font(14.0)));
            if taken {
                ui.label(RichText::new("Another pilot already has this name").font(font(11.5)).color(ATTENTION));
            } else if empty {
                ui.label(RichText::new("Give the pilot a name").font(font(11.5)).color(ATTENTION));
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("Start from").font(font(12.0)).color(MUTED));
                if ui.button("All V").clicked() {
                    for s in e.skills.clone() {
                        e.set(s, 5);
                    }
                }
                if ui.button("All 0").clicked() {
                    for s in e.skills.clone() {
                        e.set(s, 0);
                    }
                }
                let synced: Vec<(u64, String)> = sh.accounts.iter().filter(|a| sh.has_skills(a.character_id)).map(|a| (a.character_id, a.name.clone())).collect();
                let mut from: Option<u64> = None;
                egui::ComboBox::from_id_salt("fleet_pilot_copy").selected_text("Copy from…").show_ui(ui, |ui| {
                    if synced.is_empty() {
                        ui.label(RichText::new("No characters with synced skills").color(MUTED));
                    }
                    for (id, name) in &synced {
                        if ui.selectable_label(false, name).clicked() {
                            from = Some(*id);
                        }
                    }
                });
                if let Some(id) = from
                    && let Some(cs) = sh.skills.get(&id)
                {
                    for s in e.skills.clone() {
                        e.set(s, cs.levels.get(&s).copied().unwrap_or(0));
                    }
                    // and their mining implants
                    let theirs = sh.implants.get(&id).cloned().unwrap_or_default();
                    for slot in e.slots.keys().copied().collect::<Vec<_>>() {
                        let pick = e.slots[&slot].iter().copied().find(|t| theirs.contains(t));
                        e.put(slot, pick);
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let n = e.below_v();
                    let t = match n {
                        0 => "All skills at V".to_string(),
                        1 => "1 skill below V".to_string(),
                        n => format!("{n} skills below V"),
                    };
                    ui.label(RichText::new(t).font(font(12.0)).color(MUTED));
                });
            });
            ui.add(egui::TextEdit::singleline(&mut e.search).hint_text("Search skills").desired_width(DIALOG_W));
            let q = e.search.trim().to_lowercase();
            let shown: Vec<u32> = e.skills.iter().copied().filter(|s| q.is_empty() || d.name(*s).to_lowercase().contains(&q)).collect();
            let list_h = if e.slots.is_empty() { 420.0 } else { 330.0 };
            egui::ScrollArea::vertical().id_salt("fleet_pilot_skills").max_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
                if shown.is_empty() {
                    ui.label(RichText::new(if e.skills.is_empty() { "Update game data to set skills" } else { "No skills match" }).color(MUTED));
                }
                let mut k = 0;
                while k < shown.len() {
                    let group = d.group_name(shown[k]).to_string();
                    let end = shown[k..].iter().position(|s| d.group_name(*s) != group).map_or(shown.len(), |n| k + n);
                    ui.add_space(4.0);
                    ui.label(RichText::new(if group.is_empty() { "Other" } else { &group }).font(font_bold(12.0)).color(GOLD_PALE));
                    egui::Grid::new(("fleet_pilot_group", k)).num_columns(2).min_col_width(DIALOG_W / 2.0 - 12.0).spacing(vec2(16.0, 3.0)).show(ui, |ui| {
                        for (n, &s) in shown[k..end].iter().enumerate() {
                            let mut lvl = e.level(s);
                            if level_row(ui, d, s, &mut lvl) {
                                e.set(s, lvl);
                            }
                            if n % 2 == 1 {
                                ui.end_row();
                            }
                        }
                    });
                    k = end;
                }
            });
            if !e.slots.is_empty() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Implants").font(font_bold(12.0)).color(GOLD_PALE));
                    ui.label(RichText::new("only slots with an implant that changes mining").font(font(11.5)).color(MUTED));
                });
                for slot in e.slots.keys().copied().collect::<Vec<_>>() {
                    let current = e.in_slot(slot);
                    let mut pick = current;
                    ui.horizontal(|ui| {
                        ui.add_sized(vec2(52.0, 18.0), egui::Label::new(RichText::new(format!("Slot {slot}")).font(font(12.5)).color(MUTED)));
                        let shown = current.map_or_else(|| "Empty".to_string(), |t| d.name(t));
                        egui::ComboBox::from_id_salt(("fleet_pilot_implant", slot)).width(300.0).selected_text(shown).show_ui(ui, |ui| {
                            ui.selectable_value(&mut pick, None, RichText::new("Empty").color(MUTED));
                            for &t in &e.slots[&slot] {
                                ui.selectable_value(&mut pick, Some(t), d.name(t));
                            }
                        });
                    });
                    if pick != current {
                        e.put(slot, pick);
                    }
                }
            }
            let note = "Only skills the Fleet Planner uses: the ones the hulls, modules, crystals, charges and drones in your fits need, and the ones that \
                        change them. Click a square to set the level; click the first square of a level-I skill to clear it.";
            ui.label(RichText::new(note).font(font(11.5)).color(MUTED));
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add_enabled(!taken && !empty, egui::Button::new(RichText::new("Save").color(GROUND).strong()).fill(GOLD)).clicked() {
                        close = Some(Close::Save);
                    }
                    if ui.button("Cancel").clicked() {
                        close = Some(Close::Cancel);
                    }
                });
            });
        });
        if modal.should_close() && close.is_none() {
            close = Some(Close::Cancel);
        }
        match close {
            None => self.pilot_edit = Some(e),
            Some(Close::Cancel) => {}
            Some(Close::Save) => {
                if let Some(h) = self.hypos.iter_mut().find(|h| h.id == e.id) {
                    h.name = e.name.trim().to_string();
                    h.levels = e.levels.into_iter().filter(|(_, l)| *l < 5).collect();
                    h.implants = e.implants;
                    self.hypos_changed = true;
                }
            }
        }
    }
}

/// One skill: five clickable squares and its name with the level ("Exhumers IV", "Exhumers ·
/// untrained"). Returns true if the level changed.
fn level_row(ui: &mut Ui, d: &DogmaData, skill: u32, level: &mut u8) -> bool {
    let label = if *level == 0 { format!("{} · untrained", d.name(skill)) } else { format!("{} {}", d.name(skill), tetherworks_core::map::roman(*level)) };
    let colour = if *level == 0 { MUTED } else { TRAINED };
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for i in 1..=5u8 {
            let (r, resp) = ui.allocate_exact_size(Vec2::splat(SQ), Sense::click());
            let p = ui.painter();
            if i <= *level {
                p.rect_filled(r, 0.0, TRAINED);
            } else {
                p.rect_stroke(r, 0.0, Stroke::new(1.0, UNTRAINED_EDGE), egui::StrokeKind::Inside);
            }
            if resp.hovered() {
                p.rect_stroke(r.expand(1.0), 0.0, Stroke::new(1.0, GOLD_PALE), egui::StrokeKind::Outside);
            }
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                *level = if *level == 1 && i == 1 { 0 } else { i };
                changed = true;
            }
        }
        ui.add_space(6.0);
        let w = DIALOG_W / 2.0 - 12.0 - 5.0 * SQ - 14.0;
        let (r, resp) = ui.allocate_exact_size(vec2(w, 16.0), Sense::hover());
        let bg = ui.visuals().window_fill;
        let cut = marquee(ui, ui.painter(), r, &label, font(12.5), colour, bg, resp.hovered(), resp.id, false);
        if cut && !animations() {
            resp.on_hover_text(&label);
        }
    });
    changed
}
