//! Small drawing helpers and widgets shared by the shell and the tools.

use super::theme::*;
use eframe::egui::{self, Align2, Color32, CursorIcon, Pos2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};

pub const DIAL_R: f32 = 30.0;
pub const DIAL_INNER_R: f32 = 21.0;

pub fn combo(ui: &mut Ui, id: &str, width: f32, value: &mut usize, options: &[&str]) {
    // Tall enough to show every option without scrolling.
    egui::ComboBox::from_id_salt(id).width(width).height(500.0).selected_text(options[*value]).show_ui(ui, |ui| {
        for (i, o) in options.iter().enumerate() {
            ui.selectable_value(value, i, *o);
        }
    });
}

/// − value + control. Returns the new value when changed.
pub fn stepper(ui: &mut Ui, value: i32, min: i32, max: i32, step: i32, enabled: bool) -> Option<i32> {
    let mut out = None;
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal(|ui| {
            let b = |t: &str| egui::Button::new(RichText::new(t).font(font_bold(14.0))).min_size(vec2(30.0, 26.0));
            if ui.add_enabled(value > min, b("−")).clicked() {
                out = Some((value - step).max(min));
            }
            let mut v = value;
            let r = ui.add(egui::DragValue::new(&mut v).range(min..=max).speed(0.1 * step as f64).min_decimals(0));
            if r.changed() {
                out = Some(v);
            }
            if ui.add_enabled(value < max, b("+")).clicked() {
                out = Some((value + step).min(max));
            }
        });
    });
    out
}

pub fn elide(p: &egui::Painter, text: &str, font: egui::FontId, max_w: f32) -> String {
    let w = |s: &str| p.layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE).size().x;
    if w(text) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let s: String = chars[..mid].iter().collect::<String>() + "…";
        if w(&s) <= max_w { lo = mid } else { hi = mid - 1 }
    }
    chars[..lo].iter().collect::<String>().trim_end().to_string() + "…"
}

pub fn now_hhmm() -> String {
    // Local time isn't in std; UTC matches EVE time, which players know well.
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("{:02}:{:02} EVE", (secs / 3600) % 24, (secs / 60) % 60)
}

/// Divider line with a short gold lead-in, as under group headers. `y` is the line's top.
pub fn paint_divider(p: &egui::Painter, left: f32, right: f32, y: f32) {
    let style = card_style();
    if style == CardStyle::Machined {
        let mut x = left;
        while x < right {
            p.rect_filled(Rect::from_min_max(pos2(x, y), pos2((x + 8.0).min(right), y + 1.0)), 0, BORDER);
            x += 12.0;
        }
    } else {
        p.rect_filled(Rect::from_min_size(pos2(left, y), vec2(right - left, 1.0)), 0, BORDER);
    }
    if style.industrial() {
        // lead-in with an angled end
        let pts = vec![pos2(left, y - 1.0), pos2(left + 36.0, y - 1.0), pos2(left + 33.0, y + 2.0), pos2(left, y + 2.0)];
        p.add(egui::Shape::convex_polygon(pts, GOLD, Stroke::NONE));
    } else {
        p.rect_filled(Rect::from_min_size(pos2(left, y - 1.0), vec2(36.0, 3.0)), 1, GOLD);
    }
}

/// Legend marker: a dot, or a small diamond in the industrial styles.
pub fn paint_marker(p: &egui::Painter, c: Pos2, color: Color32) {
    if card_style().industrial() {
        let d = 4.2;
        p.add(egui::Shape::convex_polygon(
            vec![c + vec2(0.0, -d), c + vec2(d, 0.0), c + vec2(0.0, d), c + vec2(-d, 0.0)],
            color,
            Stroke::NONE,
        ));
    } else {
        p.circle_filled(c, 4.0, color);
    }
}

/// One choice in Preferences › Card style: a small preview drawn in that style, and its name.
pub fn style_tile(ui: &mut Ui, style: CardStyle, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(128.0, 112.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let p = ui.painter();
    let pv = Rect::from_min_size(rect.min, vec2(rect.width(), 76.0));
    let border = if selected {
        Stroke::new(2.0, GOLD)
    } else if resp.hovered() {
        Stroke::new(1.0, Color32::from_rgb(0x5a, 0x53, 0x4c))
    } else {
        Stroke::new(1.0, BORDER)
    };
    shape_fill_as(style, p, pv, 8.0, 8.0, CHARCOAL);
    shape_stroke_as(style, p, pv, 8.0, 8.0, border);
    let mini = Rect::from_center_size(pv.center(), vec2(84.0, 44.0));
    shape_fill_as(style, p, mini, 8.0, 8.0, CARD_OWNED);
    shape_stroke_as(style, p, mini, 8.0, 8.0, Stroke::new(1.2, pale_gold_a(130)));
    p.text(pos2(rect.center().x, pv.bottom() + 14.0), Align2::CENTER_CENTER, style.label(), font_bold(13.0), if selected { GOLD } else { TEXT });
    p.text(pos2(rect.center().x, pv.bottom() + 30.0), Align2::CENTER_CENTER, style.blurb(), font(11.5), MUTED);
    resp
}

/// A toolbar/tab button drawn in the current card style. `on` = selected (gold).
pub fn shaped_button(ui: &mut Ui, label: &str, on: bool, height: f32) -> egui::Response {
    let color = if on { GROUND } else { TEXT };
    let galley = ui.painter().layout_no_wrap(label.to_string(), if on { font_bold(13.5) } else { font(13.5) }, color);
    let size = vec2(galley.size().x + 22.0, height.max(galley.size().y + 10.0));
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let border = if on {
        GOLD
    } else if resp.hovered() {
        GOLD_PALE
    } else {
        BORDER
    };
    shape(ui.painter(), rect, 6.0, CUT_SMALL, if on { GOLD } else { CHARCOAL }, Stroke::new(1.0, border));
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Progress dial: outer ring = owned (pale gold), inner ring = fully researched (gold), % owned in the middle.
pub fn paint_dial(p: &egui::Painter, c: Pos2, owned: f32, full: f32, complete: bool) {
    paint_dial_r(p, c, DIAL_R, owned, full, complete);
}

/// The progress dial at outer radius `r`: rings, gap and % all scale with it (DIAL_R = the usual size).
pub fn paint_dial_r(p: &egui::Painter, c: Pos2, r: f32, owned: f32, full: f32, complete: bool) {
    let k = r / DIAL_R;
    paint_arc(p, c, r, 1.0, Stroke::new(6.0 * k, SLOT));
    paint_arc(p, c, r, owned, Stroke::new(6.0 * k, GOLD_PALE));
    let inner = DIAL_INNER_R * k;
    paint_arc(p, c, inner, 1.0, Stroke::new(4.0 * k, SLOT));
    paint_arc(p, c, inner, full, Stroke::new(4.0 * k, GOLD));
    let pct = (owned * 100.0).floor() as u32;
    p.text(c, Align2::CENTER_CENTER, format!("{pct}%"), font_bold(11.5 * k), if complete { GOLD } else { TEXT });
}

/// "X / Y owned" and "N researched", each with a dot in its dial colour. `at` is the first line's left middle.
pub fn paint_legend(p: &egui::Painter, at: Pos2, owned: usize, total: usize, full: usize) {
    for (dy, color, text) in [
        (0.0, GOLD_PALE, format!("{owned} / {total} owned")),
        (18.0, GOLD, format!("{full} researched")),
    ] {
        paint_marker(p, at + vec2(4.0, dy), color);
        p.text(at + vec2(14.0, dy), Align2::LEFT_CENTER, text, font_bold(12.0), MUTED);
    }
}

/// A clockwise arc starting at 12 o'clock covering `frac` of a full circle.
pub fn paint_arc(p: &egui::Painter, c: Pos2, r: f32, frac: f32, stroke: Stroke) {
    let frac = frac.clamp(0.0, 1.0);
    if frac <= 0.0 {
        return;
    }
    if frac >= 1.0 {
        // a closed path, centred on `r` like the arcs (circle_stroke draws outside the radius,
        // which left the arcs sitting off their tracks)
        let pts: Vec<Pos2> = (0..96).map(|k| c + vec2((k as f32 / 96.0 * std::f32::consts::TAU).cos(), (k as f32 / 96.0 * std::f32::consts::TAU).sin()) * r).collect();
        p.add(egui::Shape::closed_line(pts, stroke));
        return;
    }
    let n = ((96.0 * frac).ceil() as usize).max(2);
    let a0 = -std::f32::consts::FRAC_PI_2;
    let pts: Vec<Pos2> = (0..=n)
        .map(|k| {
            let a = a0 + std::f32::consts::TAU * frac * k as f32 / n as f32;
            c + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    p.add(egui::Shape::line(pts, stroke));
}

/// A gold "Beta" pill, beside a Beta tool's title.
pub fn beta_pill(ui: &mut Ui) -> egui::Response {
    let g = ui.painter().layout_no_wrap("Beta".to_string(), font_bold(12.0), GROUND);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 16.0, 22.0), Sense::hover());
    shape_fill(ui.painter(), rect, 5.0, 5.0, GOLD);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, GROUND);
    resp.on_hover_text("This tool works and is still being smoothed out")
}

/// "⌂ Tetherworks": goes back to the hub. A small painted house, so it doesn't depend on font glyphs.
pub fn home_button(ui: &mut Ui) -> egui::Response {
    let galley = ui.painter().layout_no_wrap("Tetherworks".to_string(), font_bold(13.5), TEXT);
    let size = vec2(galley.size().x + 22.0 + 20.0, 30.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let border = if resp.hovered() { GOLD_PALE } else { SLOT_BORDER };
    let p = ui.painter();
    shape(p, rect, 6.0, CUT_SMALL, SLOT, Stroke::new(1.0, border));
    // house: roof + walls + door, 12 px wide
    let c = pos2(rect.left() + 11.0 + 6.0, rect.center().y);
    let stroke = Stroke::new(1.6, GOLD_PALE);
    p.line(vec![pos2(c.x - 7.0, c.y - 0.5), pos2(c.x, c.y - 6.5), pos2(c.x + 7.0, c.y - 0.5)], stroke);
    p.line(
        vec![pos2(c.x - 5.0, c.y - 1.5), pos2(c.x - 5.0, c.y + 5.5), pos2(c.x + 5.0, c.y + 5.5), pos2(c.x + 5.0, c.y - 1.5)],
        stroke,
    );
    p.line_segment([pos2(c.x, c.y + 5.5), pos2(c.x, c.y + 2.0)], stroke);
    p.galley(pos2(rect.left() + 31.0, rect.center().y - galley.size().y / 2.0), galley, TEXT);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Release notes: lines starting "- " become bullets with wrapped, indented text.
pub fn notes_ui(ui: &mut Ui, notes: &str) {
    if notes.trim().is_empty() {
        ui.label(RichText::new("No notes were written for this release.").color(MUTED));
        return;
    }
    ui.spacing_mut().item_spacing.y = 6.0;
    for line in notes.lines().map(str::trim).filter(|l| !l.is_empty()) {
        match line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            Some(item) => {
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new("•").color(GOLD_PALE));
                    ui.add(egui::Label::new(item).wrap());
                });
            }
            None => {
                ui.add(egui::Label::new(line).wrap());
            }
        }
    }
}

/// 4210 → "4,210".
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Short form for tight spaces: 4.63M, 13.9K, 3,475.
pub fn compact(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1e6)
    } else if n >= 10_000 {
        format!("{:.1}K", n as f64 / 1e3)
    } else {
        thousands(n)
    }
}

/// Seconds as "2d 4h", "3h 20m" or "45m".
pub fn duration(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    let (d, h, m) = (s / 86_400, s % 86_400 / 3_600, s % 3_600 / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{s}s")
    }
}

// ----------------------------------------------------------------------------- marquee text
/// How far (0..=1) a hovered name has slid, `t` seconds after the hover began: a short pause, slide
/// to the end, hold, slide back, hold, repeat.
pub fn marquee_pos(t: f64, travel: f64) -> f32 {
    const DELAY: f64 = 0.35;
    const HOLD: f64 = 0.6;
    let ease = |x: f64| x * x * (3.0 - 2.0 * x);
    let cycle = 2.0 * (travel + HOLD);
    let t = (t - DELAY).max(0.0) % cycle;
    let f = if t < HOLD {
        0.0
    } else if t < HOLD + travel {
        ease((t - HOLD) / travel)
    } else if t < 2.0 * HOLD + travel {
        1.0
    } else {
        1.0 - ease((t - 2.0 * HOLD - travel) / travel)
    };
    f as f32
}

/// A soft edge: `bg` fading in from transparent across `r`, towards the right (or left).
pub fn fade(p: &egui::Painter, r: Rect, bg: Color32, to_right: bool) {
    let (l, rt) = if to_right { (Color32::TRANSPARENT, bg) } else { (bg, Color32::TRANSPARENT) };
    let mut m = egui::Mesh::default();
    m.colored_vertex(r.left_top(), l);
    m.colored_vertex(r.right_top(), rt);
    m.colored_vertex(r.right_bottom(), rt);
    m.colored_vertex(r.left_bottom(), l);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(m);
}

/// Text in `area` (vertically centred) that fades out at the right when it doesn't fit, and slides
/// across and back while `hovered` (with Animations on, and not in screenshot runs). `bg` is the
/// colour behind it, for the fades; `id` keeps the hover start time. Returns true if it doesn't fit
/// (callers can show the whole text as a tooltip when animations are off).
#[allow(clippy::too_many_arguments)]
pub fn marquee(ui: &Ui, p: &egui::Painter, area: Rect, text: &str, font: egui::FontId, color: Color32, bg: Color32, hovered: bool, id: egui::Id, test: bool) -> bool {
    let g = p.layout_no_wrap(text.to_string(), font, color);
    let over = g.size().x - area.width();
    let key = id.with("marquee");
    let slide = over > 1.0 && hovered && animations() && !test;
    let mut x = 0.0;
    if slide {
        let now = ui.input(|i| i.time);
        let start = ui.ctx().memory_mut(|m| *m.data.get_temp_mut_or_insert_with(key, || now));
        let shift = over + 16.0;
        let travel = (shift as f64 / 40.0).max(1.6); // about 40 px a second
        x = -shift * marquee_pos(now - start, travel);
        ui.ctx().request_repaint();
    } else {
        ui.ctx().memory_mut(|m| m.data.remove::<f64>(key));
    }
    let clip = p.with_clip_rect(area.intersect(p.clip_rect()));
    clip.galley(pos2(area.left() + x, area.center().y - g.size().y / 2.0), g, color);
    if over > 1.0 {
        let (t, b) = (area.top() + 1.0, area.bottom() - 1.0);
        fade(&clip, Rect::from_min_max(pos2(area.right() - 22.0_f32.min(area.width() / 3.0), t), pos2(area.right(), b)), bg, true);
        if slide {
            fade(&clip, Rect::from_min_max(pos2(area.left(), t), pos2(area.left() + 14.0_f32.min(area.width() / 4.0), b)), bg, false);
        }
    }
    over > 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_and_time_formats() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(4210), "4,210");
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(compact(3475), "3,475");
        assert_eq!(compact(13_900), "13.9K");
        assert_eq!(compact(4_630_000), "4.63M");
        assert_eq!(duration(2.0 * 86_400.0 + 4.0 * 3_600.0 + 59.0), "2d 4h");
        assert_eq!(duration(3.0 * 3_600.0 + 20.0 * 60.0), "3h 20m");
        assert_eq!(duration(45.0 * 60.0), "45m");
        assert_eq!(duration(30.0), "30s");
    }
}
