//! The hub's grid: every tile, character and link sits on cells (144×110pt, 14pt gaps), in
//! sections stacked down the hub. Each section is a band of the same columns. Items stay where
//! they're dropped; when a narrow window can't fit one there, it's drawn in the section's first
//! free cell and goes back when there's room. Saved in settings.json as `hub_layout`.
//! Plan: claude/hub-grid.md.

use eframe::egui::{Pos2, Rect, vec2};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const CELL_W: f32 = 144.0;
pub const CELL_H: f32 = 110.0;
pub const GAP: f32 = 14.0;

/// What a grid item is, which decides the sizes it can take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Tool,
    Character,
    Link,
    /// "+ Add character" / "+ Add link"
    Add,
}

impl Kind {
    /// Sizes it can take, (width, height) in cells.
    pub fn sizes(self) -> &'static [(u16, u16)] {
        match self {
            Kind::Tool => &[(1, 1), (2, 1), (1, 2), (2, 2), (3, 2), (4, 2), (3, 3)],
            Kind::Character => &[(1, 1), (2, 1), (3, 1), (2, 2)],
            Kind::Link => &[(1, 1), (2, 1), (3, 1)],
            Kind::Add => &[(1, 1), (2, 1)],
        }
    }

    pub fn default_size(self) -> (u16, u16) {
        if self == Kind::Tool { (2, 2) } else { (2, 1) }
    }

    pub fn allows(self, w: u16, h: u16) -> bool {
        self.sizes().contains(&(w, h))
    }
}

pub const ADD_CHAR: &str = "add:char";
pub const ADD_LINK: &str = "add:link";
/// New tools join whichever section holds this one.
const HOME_TOOL: &str = "tool:collection";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Section {
    pub id: String,
    pub name: String,
    /// A fixed number of rows, or None for Auto: what's in it plus one spare row.
    #[serde(default)]
    pub rows: Option<u16>,
}

/// Where an item is saved: its section, and its cell (None until first placed).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Spot {
    pub s: String,
    #[serde(default)]
    pub c: Option<u16>,
    #[serde(default)]
    pub r: Option<u16>,
    pub w: u16,
    pub h: u16,
}

/// How many columns the hub has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Columns {
    /// As many as fit, stretched to fill the window.
    #[default]
    Auto,
    /// Just enough for what's placed (to the rightmost item), 144pt wide and centred; one more
    /// appears on the right while something is being dragged.
    Fit,
    /// This many, 144pt wide and centred (fewer if the window can't fit them).
    Fixed(u16),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    #[serde(default = "one")]
    pub version: u32,
    /// Items only click: no dragging, resizing or section editing.
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub columns: Columns,
    pub sections: Vec<Section>,
    #[serde(default)]
    pub items: BTreeMap<String, Spot>,
    /// Items taken off the hub, waiting in the tray. Their spots stay in `items`, so they keep
    /// their size and last section.
    #[serde(default)]
    pub hidden: Vec<String>,
}

fn one() -> u32 {
    1
}

impl Default for Layout {
    fn default() -> Self {
        let sec = |id: &str, name: &str| Section { id: id.into(), name: name.into(), rows: None };
        Self { version: 1, locked: false, columns: Columns::Auto, sections: vec![sec("tools", "Tools"), sec("chars", "EVE Characters"), sec("links", "Links")], items: BTreeMap::new(), hidden: Vec::new() }
    }
}

/// An item as drawn this frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub id: String,
    pub kind: Kind,
    pub c: u16,
    pub r: u16,
    pub w: u16,
    pub h: u16,
    /// Drawn away from its saved cell because the window is too narrow for it there.
    pub moved: bool,
}

impl Placed {
    fn overlaps(&self, c: u16, r: u16, w: u16, h: u16) -> bool {
        c < self.c + self.w && self.c < c + w && r < self.r + self.h && self.r < r + h
    }
}

/// A section as drawn this frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Band {
    pub placed: Vec<Placed>,
    /// Rows its items reach down to.
    pub used: u16,
    /// Rows drawn: the fixed count (or more, if items spill past it), or for Auto what's used
    /// (at least one), plus a spare row while something is being dragged.
    pub rows: u16,
    /// Fixed rows, but its items need more.
    pub over: bool,
}

impl Band {
    pub fn get(&self, id: &str) -> Option<&Placed> {
        self.placed.iter().find(|p| p.id == id)
    }

    /// Whether a w×h item fits at (c, r) among this band's items, ignoring `skip`.
    #[allow(clippy::too_many_arguments)]
    fn free(&self, cols: u16, max_rows: Option<u16>, skip: &[&str], c: u16, r: u16, w: u16, h: u16) -> bool {
        c + w <= cols && max_rows.is_none_or(|n| r + h <= n) && !self.placed.iter().any(|p| !skip.contains(&p.id.as_str()) && p.overlaps(c, r, w, h))
    }
}

/// What dropping the dragged item would do.
#[derive(Clone, Debug, PartialEq)]
pub enum DropKind {
    Move,
    /// The other item takes the dragged one's old cell.
    Swap(String),
    Blocked,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DropPlan {
    /// Index of the section it lands in.
    pub to: usize,
    pub c: u16,
    pub r: u16,
    pub w: u16,
    pub h: u16,
    pub kind: DropKind,
}

/// Cells as laid out across the available width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub cols: u16,
    pub col_w: f32,
    /// From the left of the available width to the first column (centred grids).
    pub ox: f32,
}

impl Grid {
    /// Columns stretched to fill the width (Auto).
    pub fn new(avail: f32) -> Self {
        let cols = Self::max_cols(avail);
        let col_w = ((avail - GAP * (cols - 1) as f32) / cols as f32).max(40.0);
        Self { cols, col_w, ox: 0.0 }
    }

    /// How many 144pt columns fit in `avail`.
    pub fn max_cols(avail: f32) -> u16 {
        (((avail + GAP) / (CELL_W + GAP)).floor() as u16).max(1)
    }

    /// `n` 144pt columns centred in `avail` (fewer if they don't fit). `spare` adds one more on
    /// the right, without moving the others.
    pub fn centred(avail: f32, n: u16, spare: bool) -> Self {
        let max = Self::max_cols(avail);
        let n = n.clamp(1, max);
        let ox = ((avail - (n as f32 * (CELL_W + GAP) - GAP)) / 2.0).max(0.0);
        Self { cols: if spare { (n + 1).min(max) } else { n }, col_w: CELL_W, ox }
    }

    /// Width from the first column's left to the last one's right.
    pub fn width(&self) -> f32 {
        self.cols as f32 * (self.col_w + GAP) - GAP
    }

    pub fn rect(&self, origin: Pos2, c: u16, r: u16, w: u16, h: u16) -> Rect {
        Rect::from_min_size(
            origin + vec2(self.ox + c as f32 * (self.col_w + GAP), r as f32 * (CELL_H + GAP)),
            vec2(w as f32 * self.col_w + (w - 1) as f32 * GAP, h as f32 * CELL_H + (h - 1) as f32 * GAP),
        )
    }

    pub fn band_height(rows: u16) -> f32 {
        rows.max(1) as f32 * (CELL_H + GAP) - GAP
    }

    /// The cell an item's top-left corner at `at` snaps to (may be negative: callers clamp).
    pub fn snap(&self, origin: Pos2, at: Pos2) -> (i32, i32) {
        let d = at - origin - vec2(self.ox, 0.0);
        ((d.x / (self.col_w + GAP)).round() as i32, (d.y / (CELL_H + GAP)).round() as i32)
    }

    /// Whole cells a resize of `d` points adds or removes.
    pub fn cells(&self, dx: f32, dy: f32) -> (i32, i32) {
        ((dx / (self.col_w + GAP)).round() as i32, (dy / (CELL_H + GAP)).round() as i32)
    }
}

/// Every free (c, r) in reading order where a w×h item fits, over an occupancy map.
struct Occ {
    cols: u16,
    cells: Vec<bool>,
}

impl Occ {
    fn used(&self, c: u16, r: u16) -> bool {
        self.cells.get(r as usize * self.cols as usize + c as usize).copied().unwrap_or(false)
    }
    fn fits(&self, c: u16, r: u16, w: u16, h: u16) -> bool {
        c + w <= self.cols && (r..r + h).all(|y| (c..c + w).all(|x| !self.used(x, y)))
    }
    fn mark(&mut self, c: u16, r: u16, w: u16, h: u16) {
        let need = (r + h) as usize * self.cols as usize;
        if self.cells.len() < need {
            self.cells.resize(need, false);
        }
        for y in r..r + h {
            for x in c..c + w {
                self.cells[y as usize * self.cols as usize + x as usize] = true;
            }
        }
    }
    fn first_free(&self, w: u16, h: u16) -> (u16, u16) {
        let mut p = 0u32;
        loop {
            let (r, c) = ((p / self.cols as u32) as u16, (p % self.cols as u32) as u16);
            if self.fits(c, r, w, h) {
                return (c, r);
            }
            p += 1;
        }
    }
}

impl Layout {
    /// The grid for `avail` points of width; `dragging` adds Fit's spare column.
    pub fn grid(&self, avail: f32, dragging: bool) -> Grid {
        self.grid_for(avail, dragging, 1)
    }

    /// The same, with Fit at least `need` columns wide (an item coming from the tray).
    pub fn grid_for(&self, avail: f32, dragging: bool, need: u16) -> Grid {
        match self.columns {
            Columns::Auto => Grid::new(avail),
            Columns::Fixed(n) => Grid::centred(avail, n, false),
            Columns::Fit => Grid::centred(avail, self.fit_cols().map_or_else(|| Grid::max_cols(avail), |n| n.max(need)), dragging),
        }
    }

    /// Columns reaching to the rightmost placed item (at least as wide as the widest item), or
    /// None if nothing has been placed yet.
    fn fit_cols(&self) -> Option<u16> {
        let shown = || self.items.iter().filter(|(id, _)| !self.is_hidden(id)).map(|(_, s)| s);
        let right = shown().filter_map(|s| s.c.map(|c| c + s.w)).max()?;
        let widest = shown().map(|s| s.w).max().unwrap_or(1);
        Some(right.max(widest))
    }

    pub fn is_hidden(&self, id: &str) -> bool {
        self.hidden.iter().any(|h| h == id)
    }

    /// Takes an item off the hub and into the tray.
    pub fn hide(&mut self, id: &str) {
        if self.items.contains_key(id) && !self.is_hidden(id) {
            self.hidden.push(id.to_string());
        }
    }

    fn section_index(&self, id: &str) -> Option<usize> {
        self.sections.iter().position(|s| s.id == id)
    }

    /// The section a new item joins: beside its "+ Add" button, or with Blueprint Collection.
    fn home(&self, id: &str, kind: Kind) -> String {
        let with = |other: &str, fallback: &str| {
            self.items
                .get(other)
                .map(|s| s.s.clone())
                .filter(|s| self.section_index(s).is_some())
                .or_else(|| self.section_index(fallback).map(|_| fallback.to_string()))
                .unwrap_or_else(|| self.sections[0].id.clone())
        };
        match kind {
            Kind::Add if id == ADD_CHAR => with("", "chars"),
            Kind::Add => with("", "links"),
            Kind::Character => with(ADD_CHAR, "chars"),
            Kind::Link => with(ADD_LINK, "links"),
            Kind::Tool => with(HOME_TOOL, "tools"),
        }
    }

    /// Matches the saved items to what's on the hub now: forgets ones that are gone, mends ones
    /// in a section that no longer exists or at a size they can't take, and adds new ones beside
    /// their "+ Add" button. `items` is everything there is, hidden or not, in hub order.
    /// Returns true if anything changed.
    pub fn sync(&mut self, items: &[(String, Kind)]) -> bool {
        let before = self.clone();
        if self.sections.is_empty() {
            self.sections = Layout::default().sections;
        }
        self.items.retain(|id, _| items.iter().any(|(i, _)| i == id));
        self.hidden.retain(|id| items.iter().any(|(i, _)| i == id));
        let first = self.sections[0].id.clone();
        for (id, kind) in items {
            if let Some(spot) = self.items.get_mut(id) {
                if !self.sections.iter().any(|s| s.id == spot.s) {
                    *spot = Spot { s: first.clone(), c: None, r: None, w: spot.w, h: spot.h };
                }
                if !kind.allows(spot.w, spot.h) {
                    (spot.w, spot.h) = kind.default_size();
                }
            }
        }
        // the "+ Add" buttons first, so new characters and links can find them
        for pass_adds in [true, false] {
            for (id, kind) in items {
                if (*kind == Kind::Add) != pass_adds || self.items.contains_key(id) {
                    continue;
                }
                let (w, h) = kind.default_size();
                let s = self.home(id, *kind);
                self.items.insert(id.clone(), Spot { s, c: None, r: None, w, h });
            }
        }
        *self != before
    }

    /// Lays every section out for `cols` columns (`dragging`: Auto sections get a spare row),
    /// leaving hidden items out. Items keep their saved cell where it fits; the rest take the first free cell, and ones never placed before are saved there.
    /// Returns the bands and whether any spot was saved.
    pub fn arrange(&mut self, items: &[(String, Kind)], cols: u16, dragging: bool) -> (Vec<Band>, bool) {
        let mut changed = false;
        let mut bands = Vec::new();
        for sec in &self.sections {
            let mine: Vec<&(String, Kind)> = items.iter().filter(|(id, _)| self.items.get(id).is_some_and(|s| s.s == sec.id) && !self.is_hidden(id)).collect();
            let mut occ = Occ { cols, cells: Vec::new() };
            let mut band = Band::default();
            let mut rest = Vec::new();
            for (id, kind) in &mine {
                let s = &self.items[id];
                let w = s.w.min(cols);
                match (s.c, s.r) {
                    (Some(c), Some(r)) if occ.fits(c, r, w, s.h) => {
                        occ.mark(c, r, w, s.h);
                        band.placed.push(Placed { id: id.clone(), kind: *kind, c, r, w, h: s.h, moved: false });
                    }
                    _ => rest.push((id, *kind)),
                }
            }
            for (id, kind) in rest {
                let s = &self.items[id];
                let w = s.w.min(cols);
                let (c, r) = occ.first_free(w, s.h);
                occ.mark(c, r, w, s.h);
                band.placed.push(Placed { id: id.clone(), kind, c, r, w, h: s.h, moved: s.c.is_some() });
            }
            band.used = band.placed.iter().map(|p| p.r + p.h).max().unwrap_or(0);
            band.rows = match sec.rows {
                Some(n) => n.max(band.used),
                None if dragging => band.used + 1,
                None => band.used.max(1),
            };
            band.over = sec.rows.is_some_and(|n| band.used > n);
            bands.push(band);
        }
        // save first placements (outside the loop above, which borrows the sections)
        for band in &bands {
            for p in &band.placed {
                let s = self.items.get_mut(&p.id).expect("placed items are saved");
                if s.c.is_none() {
                    (s.c, s.r) = (Some(p.c), Some(p.r));
                    changed = true;
                }
            }
        }
        (bands, changed)
    }

    /// What dropping item `id` (from band `from`) with its top-left at cell (c, r) of band `to`
    /// would do. Auto sections offer one spare row; fixed ones refuse a drop past their last row.
    #[allow(clippy::too_many_arguments)]
    pub fn plan(&self, bands: &[Band], cols: u16, id: &str, from: usize, to: usize, c: i32, r: i32) -> Option<DropPlan> {
        let q = bands.get(from)?.get(id)?;
        let band = bands.get(to)?;
        let rows = self.sections.get(to)?.rows;
        let c = c.clamp(0, (cols - q.w) as i32) as u16;
        let mut r = r.max(0) as u16;
        if rows.is_none() {
            r = r.min(band.used);
        }
        let at = |kind| Some(DropPlan { to, c, r, w: q.w, h: q.h, kind });
        if rows.is_some_and(|n| r + q.h > n) {
            return at(DropKind::Blocked);
        }
        if band.free(cols, rows, &[id], c, r, q.w, q.h) {
            return at(DropKind::Move);
        }
        let hits: Vec<&Placed> = band.placed.iter().filter(|p| p.id != id && p.overlaps(c, r, q.w, q.h)).collect();
        if let [o] = hits[..] {
            let here = band.free(cols, rows, &[id, &o.id], c, r, q.w, q.h);
            let back = bands[from].free(cols, self.sections[from].rows, &[id, &o.id], q.c, q.r, o.w, o.h);
            // in the same section the other item's new place mustn't cover the dragged one's
            let clash = from == to && c < q.c + o.w && q.c < c + q.w && r < q.r + o.h && q.r < r + q.h;
            if here && back && !clash {
                return at(DropKind::Swap(o.id.clone()));
            }
        }
        at(DropKind::Blocked)
    }

    /// Carries out a drop. Returns false for a blocked one.
    pub fn apply(&mut self, bands: &[Band], id: &str, from: usize, plan: &DropPlan) -> bool {
        let Some(q) = bands.get(from).and_then(|b| b.get(id)) else { return false };
        let (to_s, from_s) = (self.sections[plan.to].id.clone(), self.sections[from].id.clone());
        match &plan.kind {
            DropKind::Blocked => return false,
            DropKind::Move => {}
            DropKind::Swap(other) => {
                if let Some(o) = self.items.get_mut(other) {
                    (o.s, o.c, o.r) = (from_s, Some(q.c), Some(q.r));
                }
            }
        }
        if let Some(s) = self.items.get_mut(id) {
            (s.s, s.c, s.r) = (to_s, Some(plan.c), Some(plan.r));
        }
        true
    }

    /// What dropping hidden item `id` from the tray with its top-left at cell (c, r) of band `to`
    /// would do: it lands if the cells are free, and never swaps (there's nowhere to swap to).
    #[allow(clippy::too_many_arguments)]
    pub fn plan_from_tray(&self, bands: &[Band], cols: u16, id: &str, to: usize, c: i32, r: i32) -> Option<DropPlan> {
        let s = self.items.get(id)?;
        let band = bands.get(to)?;
        let rows = self.sections.get(to)?.rows;
        let w = s.w.min(cols);
        let c = c.clamp(0, (cols - w) as i32) as u16;
        let mut r = r.max(0) as u16;
        if rows.is_none() {
            r = r.min(band.used);
        }
        let kind = if band.free(cols, rows, &[], c, r, w, s.h) { DropKind::Move } else { DropKind::Blocked };
        Some(DropPlan { to, c, r, w, h: s.h, kind })
    }

    /// Puts a hidden item back on the hub where `plan` says. Returns false for a blocked drop.
    pub fn place(&mut self, id: &str, plan: &DropPlan) -> bool {
        if plan.kind != DropKind::Move {
            return false;
        }
        let to = self.sections[plan.to].id.clone();
        let Some(s) = self.items.get_mut(id) else { return false };
        (s.s, s.c, s.r) = (to, Some(plan.c), Some(plan.r));
        self.hidden.retain(|h| h != id);
        true
    }

    /// Puts a hidden item back in the first free cell of the section it was last in, or of the
    /// first section with room. If every section is full, its own grows to take it.
    pub fn place_first_free(&mut self, items: &[(String, Kind)], cols: u16, id: &str) -> bool {
        let Some(spot) = self.items.get(id).cloned().filter(|_| self.is_hidden(id)) else { return false };
        let (bands, _) = self.clone().arrange(items, cols, false);
        let own = self.section_index(&spot.s).unwrap_or(0);
        let w = spot.w.min(cols);
        let free = |i: usize| {
            let mut occ = Occ { cols, cells: Vec::new() };
            for p in &bands[i].placed {
                occ.mark(p.c, p.r, p.w, p.h);
            }
            occ.first_free(w, spot.h)
        };
        let to = std::iter::once(own)
            .chain((0..self.sections.len()).filter(|i| *i != own))
            .find(|&i| self.sections[i].rows.is_none_or(|n| free(i).1 + spot.h <= n))
            .unwrap_or(own);
        let (c, r) = free(to);
        self.place(id, &DropPlan { to, c, r, w, h: spot.h, kind: DropKind::Move })
    }

    /// Whether item `id` in band `b` can become w×h where it's drawn now.
    #[allow(clippy::too_many_arguments)]
    pub fn can_resize(&self, bands: &[Band], cols: u16, b: usize, id: &str, kind: Kind, w: u16, h: u16) -> bool {
        let Some(q) = bands.get(b).and_then(|x| x.get(id)) else { return false };
        kind.allows(w, h) && bands[b].free(cols, self.sections[b].rows, &[id], q.c, q.r, w, h)
    }

    /// The size nearest to `want` (w, h) that item `id` can take where it's drawn now: a corner
    /// pulled diagonally on a link still widens it. None if nothing fits.
    pub fn nearest_size(&self, bands: &[Band], cols: u16, b: usize, id: &str, kind: Kind, want: (i32, i32)) -> Option<(u16, u16)> {
        kind.sizes()
            .iter()
            .filter(|&&(w, h)| self.can_resize(bands, cols, b, id, kind, w, h))
            .min_by_key(|&&(w, h)| ((w as i32 - want.0).abs() + (h as i32 - want.1).abs(), w as i32 * h as i32))
            .copied()
    }

    /// Resizes item `id` in place (pinning it to the cell it's drawn at).
    pub fn resize(&mut self, bands: &[Band], b: usize, id: &str, w: u16, h: u16) {
        let Some(q) = bands.get(b).and_then(|x| x.get(id)) else { return };
        if let Some(s) = self.items.get_mut(id) {
            (s.w, s.h, s.c, s.r) = (w, h, Some(q.c), Some(q.r));
        }
    }

    /// Adds an empty Auto section after section `i`.
    pub fn add_section(&mut self, i: usize) {
        let n = (1..).find(|n| self.section_index(&format!("s{n}")).is_none()).unwrap_or(1);
        let at = (i + 1).min(self.sections.len());
        self.sections.insert(at, Section { id: format!("s{n}"), name: "New section".into(), rows: None });
    }

    /// Removes section `i`; its items join the section above (or below, for the first), in its
    /// first free cells. The last section stays.
    pub fn remove_section(&mut self, i: usize) {
        if self.sections.len() <= 1 || i >= self.sections.len() {
            return;
        }
        let to = self.sections[if i > 0 { i - 1 } else { 1 }].id.clone();
        let gone = self.sections.remove(i).id;
        for s in self.items.values_mut().filter(|s| s.s == gone) {
            (s.s, s.c, s.r) = (to.clone(), None, None);
        }
    }

    /// Where section `i`'s items go if it's removed.
    pub fn removal_target(&self, i: usize) -> Option<&str> {
        (self.sections.len() > 1).then(|| self.sections[if i > 0 { i - 1 } else { 1 }].name.as_str())
    }

    pub fn move_section(&mut self, i: usize, up: bool) {
        if up && i > 0 {
            self.sections.swap(i, i - 1);
        } else if !up && i + 1 < self.sections.len() {
            self.sections.swap(i, i + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32) -> Pos2 {
        eframe::egui::pos2(x, y)
    }

    fn hub() -> Vec<(String, Kind)> {
        let mut v: Vec<(String, Kind)> = ["collection", "industry", "pi", "fleet", "market", "vault"].iter().map(|t| (format!("tool:{t}"), Kind::Tool)).collect();
        v.extend([("char:1".into(), Kind::Character), ("char:2".into(), Kind::Character), (ADD_CHAR.into(), Kind::Add)]);
        v.extend([("link:1".into(), Kind::Link), ("link:2".into(), Kind::Link), (ADD_LINK.into(), Kind::Add)]);
        v
    }

    fn laid(cols: u16) -> (Layout, Vec<Band>) {
        let mut l = Layout::default();
        l.sync(&hub());
        let (b, _) = l.arrange(&hub(), cols, true);
        (l, b)
    }

    #[test]
    fn grid_columns_stretch() {
        let g = Grid::new(2504.0);
        assert_eq!(g.cols, 15);
        assert!((g.col_w * 15.0 + GAP * 14.0 - 2504.0).abs() < 0.01, "fills the width exactly");
        assert_eq!(Grid::new(100.0).cols, 1);
        let r = g.rect(at(0.0, 0.0), 1, 1, 2, 2);
        assert_eq!(r.height(), 2.0 * CELL_H + GAP);
        assert_eq!(g.snap(at(0.0, 0.0), r.min), (1, 1));
    }

    #[test]
    fn set_and_fit_columns_are_centred() {
        // 10 columns in 2504pt: 144pt wide, centred
        let g = Grid::centred(2504.0, 10, false);
        assert_eq!((g.cols, g.col_w), (10, CELL_W));
        assert!((g.ox * 2.0 + g.width() - 2504.0).abs() < 0.01);
        assert_eq!(g.snap(at(0.0, 0.0), g.rect(at(0.0, 0.0), 3, 0, 1, 1).min), (3, 0));
        // more than fit: as many as fit
        assert_eq!(Grid::centred(800.0, 10, false).cols, 5);
        // Fit: to the rightmost item, plus a spare column on the right while dragging
        let (mut l, _) = laid(15);
        l.columns = Columns::Fit;
        let g = l.grid(2504.0, false);
        assert_eq!(g.cols, 12, "the six tools reach column 12");
        let d = l.grid(2504.0, true);
        assert_eq!((d.cols, d.ox), (13, g.ox), "the spare column doesn't move the others");
        // nothing placed yet: as many as fit
        assert_eq!(Layout { columns: Columns::Fit, ..Layout::default() }.grid(2504.0, false).cols, 15);
        l.columns = Columns::Fixed(8);
        assert_eq!(l.grid(2504.0, true).cols, 8, "a set number has no spare column");
        let json = serde_json::to_string(&l).unwrap();
        assert!(json.contains(r#""columns":{"fixed":8}"#));
        assert_eq!(serde_json::from_str::<Layout>(&json).unwrap().columns, Columns::Fixed(8));
    }

    #[test]
    fn first_run_looks_like_todays_hub() {
        let (l, b) = laid(15);
        assert_eq!(l.items["tool:fleet"].s, "tools");
        assert_eq!(l.items["char:2"].s, "chars");
        assert_eq!(l.items[ADD_LINK].s, "links");
        assert_eq!((b[0].used, b[0].rows), (2, 3), "six 2×2 tiles fit one band row, plus a spare row while dragging");
        let (mut l2, _) = laid(15);
        let (still, _) = l2.arrange(&hub(), 15, false);
        assert_eq!(still[0].rows, 2, "no spare row otherwise");
        l2.add_section(2);
        let (still, _) = l2.arrange(&hub(), 15, false);
        assert_eq!(still[3].rows, 1, "an empty section keeps one row");
        let fleet = b[0].get("tool:fleet").unwrap();
        assert_eq!((fleet.c, fleet.r, fleet.w, fleet.h), (6, 0, 2, 2));
        assert_eq!(b[1].get(ADD_CHAR).unwrap().c, 4);
    }

    #[test]
    fn narrow_windows_spill_but_keep_the_saved_cell() {
        let (mut l, _) = laid(15);
        let (b, changed) = l.arrange(&hub(), 5, false);
        assert!(!changed, "spilled items aren't saved");
        let vault = b[0].get("tool:vault").unwrap();
        assert!(vault.moved && vault.c + vault.w <= 5);
        assert_eq!(l.items["tool:vault"].c, Some(10), "goes back when there's room");
        assert!(b[0].placed.iter().all(|p| p.c + p.w <= 5));
    }

    #[test]
    fn new_things_go_beside_their_add_button() {
        let (mut l, b) = laid(15);
        // move "+ Add character" into Tools, then a new character logs in
        let plan = l.plan(&b, 15, ADD_CHAR, 1, 0, 10, 2).unwrap();
        assert_eq!(plan.kind, DropKind::Move);
        assert!(l.apply(&b, ADD_CHAR, 1, &plan));
        let mut items = hub();
        items.push(("char:3".into(), Kind::Character));
        items.push(("tool:hoard".into(), Kind::Tool));
        assert!(l.sync(&items));
        assert_eq!(l.items["char:3"].s, "tools");
        assert_eq!(l.items["tool:hoard"].s, "tools");
        // gone characters are forgotten
        assert!(l.sync(&hub()));
        assert!(!l.items.contains_key("char:3"));
    }

    #[test]
    fn dropping_moves_swaps_or_blocks() {
        let (mut l, b) = laid(15);
        // fleet into the empty cells at the end of the tools row
        let p = l.plan(&b, 15, "tool:fleet", 0, 0, 12, 0).unwrap();
        assert_eq!((p.c, p.kind.clone()), (12, DropKind::Move));
        // a link onto another link: swap
        let p = l.plan(&b, 15, "link:1", 2, 2, 2, 0).unwrap();
        assert_eq!(p.kind, DropKind::Swap("link:2".into()));
        assert!(l.apply(&b, "link:1", 2, &p));
        assert_eq!((l.items["link:1"].c, l.items["link:2"].c), (Some(2), Some(0)));
        // across sections: a tool onto a character swaps them
        let (l, b) = laid(15);
        let p = l.plan(&b, 15, "tool:collection", 0, 1, 0, 0).unwrap();
        assert_eq!(p.kind, DropKind::Swap("char:1".into()));
        // half over its neighbour: the neighbour's new place would cover it, so blocked
        let p = l.plan(&b, 15, "tool:industry", 0, 0, 1, 0).unwrap();
        assert_eq!(p.kind, DropKind::Blocked);
    }

    #[test]
    fn auto_sections_offer_one_spare_row() {
        let (l, b) = laid(15);
        // dragging far below the characters lands on their spare row, not further
        let p = l.plan(&b, 15, "link:1", 2, 1, 0, 9).unwrap();
        assert_eq!((p.r, p.kind), (1, DropKind::Move));
    }

    #[test]
    fn fixed_rows_refuse_drops_past_the_last_row() {
        let (mut l, _) = laid(15);
        l.sections[1].rows = Some(1);
        let (b, _) = l.arrange(&hub(), 15, true);
        assert_eq!(b[1].rows, 1);
        assert_eq!(l.plan(&b, 15, "link:1", 2, 1, 6, 0).unwrap().kind, DropKind::Move);
        assert_eq!(l.plan(&b, 15, "link:1", 2, 1, 0, 1).unwrap().kind, DropKind::Blocked);
        // too narrow to fit: the band grows and says so
        let (b, _) = l.arrange(&hub(), 3, false);
        assert!(b[1].over && b[1].rows > 1);
    }

    #[test]
    fn resizing_stops_at_whatever_is_in_the_way() {
        let (mut l, b) = laid(15);
        assert!(!l.can_resize(&b, 15, 1, "char:1", Kind::Character, 3, 1), "char:2 is beside it");
        assert!(l.can_resize(&b, 15, 1, "char:1", Kind::Character, 2, 2));
        assert!(!l.can_resize(&b, 15, 1, "char:1", Kind::Character, 1, 2), "not a character size");
        assert!(l.can_resize(&b, 15, 0, "tool:vault", Kind::Tool, 3, 3));
        assert_eq!(l.nearest_size(&b, 15, 2, "link:1", Kind::Link, (3, 2)), Some((2, 1)), "link:2 is beside it");
        assert_eq!(l.nearest_size(&b, 15, 2, ADD_LINK, Kind::Add, (1, 3)), Some((1, 1)));
        assert_eq!(l.nearest_size(&b, 15, 0, "tool:vault", Kind::Tool, (3, 4)), Some((3, 3)));
        l.resize(&b, 0, "tool:vault", 1, 1);
        assert_eq!((l.items["tool:vault"].w, l.items["tool:vault"].h), (1, 1));
    }

    #[test]
    fn sections_add_move_and_remove() {
        let (mut l, _) = laid(15);
        l.add_section(0);
        assert_eq!(l.sections[1].name, "New section");
        assert_eq!(l.sections.len(), 4);
        l.move_section(1, false);
        assert_eq!(l.sections[1].id, "chars");
        assert_eq!(l.removal_target(1), Some("Tools"));
        l.remove_section(1);
        assert_eq!(l.items["char:1"].s, "tools");
        assert_eq!(l.items["char:1"].c, None, "placed afresh in its new section");
        let (b, changed) = l.arrange(&hub(), 15, true);
        assert!(changed);
        assert!(b[0].get("char:1").unwrap().r >= 2 || b[0].get("char:1").unwrap().c >= 12);
        while l.sections.len() > 1 {
            l.remove_section(0);
        }
        l.remove_section(0);
        assert_eq!(l.sections.len(), 1, "the last section stays");
    }

    #[test]
    fn hidden_items_leave_the_board_but_are_remembered() {
        let (mut l, _) = laid(15);
        l.resize(&laid(15).1, 0, "tool:vault", 3, 3);
        l.hide("tool:vault");
        l.hide("tool:vault");
        l.hide("char:2");
        l.hide("nothing");
        assert_eq!(l.hidden, ["tool:vault", "char:2"]);
        assert!(!l.sync(&hub()), "sync keeps hidden items");
        let (b, _) = l.arrange(&hub(), 15, false);
        assert!(b[0].get("tool:vault").is_none() && b[1].get("char:2").is_none());
        assert_eq!((l.items["tool:vault"].w, l.items["tool:vault"].h), (3, 3), "keeps its size");
        // saved and read back; layouts from before hiding have none
        let back: Layout = serde_json::from_value(serde_json::to_value(&l).unwrap()).unwrap();
        assert_eq!(back, l);
        // a hidden character that's removed is forgotten
        let gone: Vec<_> = hub().into_iter().filter(|(id, _)| id != "char:2").collect();
        assert!(l.sync(&gone));
        assert_eq!(l.hidden, ["tool:vault"]);
        // Fit ignores hidden items: five tools reach column 10
        l.columns = Columns::Fit;
        assert_eq!(l.grid(2504.0, false).cols, 10);
        // Reset is a fresh layout, so it shows everything
        assert!(Layout::default().hidden.is_empty());
        // hiding a whole section's items leaves an empty section
        for id in ["link:1", "link:2", ADD_LINK] {
            l.hide(id);
        }
        let (b, _) = l.arrange(&gone, 15, false);
        assert_eq!((b[2].placed.len(), b[2].rows), (0, 1));
    }

    #[test]
    fn the_tray_drops_onto_free_cells_only() {
        let (mut l, _) = laid(15);
        l.hide("tool:vault");
        let (b, _) = l.arrange(&hub(), 15, true);
        let p = l.plan_from_tray(&b, 15, "tool:vault", 0, 0, 0).unwrap();
        assert_eq!(p.kind, DropKind::Blocked, "no swapping from the tray");
        assert!(!l.place("tool:vault", &p) && l.is_hidden("tool:vault"));
        // into another section, at the far right: kept inside the columns
        let p = l.plan_from_tray(&b, 15, "tool:vault", 1, 40, 0).unwrap();
        assert_eq!((p.c, p.kind.clone()), (13, DropKind::Move));
        assert!(l.place("tool:vault", &p) && !l.is_hidden("tool:vault"));
        assert_eq!((l.items["tool:vault"].s.as_str(), l.items["tool:vault"].c), ("chars", Some(13)));
        // past the last row of a fixed section
        l.hide("tool:vault");
        l.sections[1].rows = Some(1);
        let (b, _) = l.arrange(&hub(), 15, true);
        assert_eq!(l.plan_from_tray(&b, 15, "tool:vault", 1, 13, 0).unwrap().kind, DropKind::Blocked);
        // Fit makes room for something wider than what's placed
        l.columns = Columns::Fit;
        assert_eq!(l.grid_for(2504.0, false, 14).cols, 14);
    }

    #[test]
    fn placing_from_the_menu_takes_the_first_free_cell() {
        let (mut l, _) = laid(15);
        l.hide("tool:collection");
        l.hide("char:1");
        assert!(l.place_first_free(&hub(), 15, "tool:collection"));
        assert_eq!((l.items["tool:collection"].c, l.items["tool:collection"].r), (Some(0), Some(0)));
        assert!(!l.place_first_free(&hub(), 15, "tool:collection"), "already on the hub");
        // its own section is full (one row, taken): the first section with room instead
        l.sections[1].rows = Some(1);
        l.items.get_mut("char:2").unwrap().c = Some(0);
        l.items.get_mut(ADD_CHAR).unwrap().c = Some(2);
        assert!(l.place_first_free(&hub(), 4, "char:1"));
        assert_eq!(l.items["char:1"].s, "tools");
        // nowhere has room: its own section grows
        l.hide("char:1");
        l.items.get_mut("char:1").unwrap().s = "chars".into();
        for s in &mut l.sections {
            s.rows = Some(1);
        }
        l.items.get_mut("link:1").unwrap().c = Some(0);
        assert!(l.place_first_free(&hub(), 4, "char:1"));
        assert_eq!((l.items["char:1"].s.as_str(), l.items["char:1"].r), ("chars", Some(1)));
    }

    #[test]
    fn saved_layout_round_trips() {
        let (l, _) = laid(15);
        let json = serde_json::to_value(&l).unwrap();
        let back: Layout = serde_json::from_value(json).unwrap();
        assert_eq!(back, l);
        let old: Layout = serde_json::from_str(r#"{"sections":[{"id":"x","name":"X"}]}"#).unwrap();
        assert_eq!((old.version, old.locked, old.sections[0].rows, old.hidden.len()), (1, false, None, 0));
    }
}
