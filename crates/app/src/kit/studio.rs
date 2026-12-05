//! Studio's look: flat square panels split by 1px rules, teal for what is on, mono
//! values. `kit`'s widgets hand over to these while `kit::skin` is `Skin::Studio`.
use super::{ACCENT, Kind, Salt, Skin, elide, f, ico, icon, mono, popup_list, sb, text_w};
use eframe::egui::{text::LayoutJob, *};

pub const CHROME: Color32 = Color32::from_rgb(0x20, 0x20, 0x20);
pub const PANEL: Color32 = Color32::from_rgb(0x25, 0x25, 0x25);
pub const VIEWER: Color32 = Color32::from_rgb(0x17, 0x17, 0x17);
pub const LANES: Color32 = Color32::from_rgb(0x1c, 0x1c, 0x1c);
pub const LANE_ON: Color32 = Color32::from_rgb(0x21, 0x21, 0x21);
pub const LANE_RULE: Color32 = Color32::from_rgb(0x17, 0x17, 0x17);
pub const RULE: Color32 = Color32::from_rgb(0x33, 0x33, 0x33);
pub const EDGE: Color32 = Color32::from_rgb(0x3f, 0x3f, 0x3f);
pub const WELL: Color32 = Color32::from_rgb(0x1f, 0x1f, 0x1f);
pub const CONTROL: Color32 = Color32::from_rgb(0x30, 0x30, 0x30);
pub const CONTROL_HOVER: Color32 = Color32::from_rgb(0x38, 0x38, 0x38);
pub const HOVER: Color32 = Color32::from_rgb(0x2a, 0x2a, 0x2a);
pub const TOOL_GROUP: Color32 = Color32::from_rgb(0x1a, 0x1a, 0x1a);
pub const KBD: Color32 = Color32::from_rgb(0x29, 0x29, 0x29);
pub const POPUP: Color32 = Color32::from_rgb(0x2b, 0x2b, 0x2b);
pub const TICK: Color32 = Color32::from_rgb(0x5b, 0x5b, 0x5b);
pub const TRACK: Color32 = Color32::from_rgb(0x3c, 0x3c, 0x3c);
pub const KNOB: Color32 = Color32::from_rgb(0xcf, 0xcf, 0xcf);
pub const KNOB_RING: Color32 = Color32::from_rgb(0x19, 0x19, 0x19);
pub const SCROLL_V: Color32 = Color32::from_rgb(0x3a, 0x3a, 0x3a);
pub const SCROLL_H: Color32 = Color32::from_rgb(0x4d, 0x4d, 0x4d);
pub const TEXT_HI: Color32 = Color32::from_rgb(0xe8, 0xe8, 0xe8);
pub const TEXT: Color32 = Color32::from_rgb(0xc8, 0xc8, 0xc8);
pub const DIM: Color32 = Color32::from_rgb(0xa0, 0xa0, 0xa0);
pub const FAINT: Color32 = Color32::from_rgb(0x92, 0x92, 0x92);
pub const QUIET: Color32 = Color32::from_rgb(0x69, 0x69, 0x69);
pub const CHEVRON: Color32 = Color32::from_rgb(0x84, 0x84, 0x84);
pub const OFF: Color32 = Color32::from_rgb(0x66, 0x66, 0x66);
pub const TEAL: Color32 = Color32::from_rgb(0x3f, 0xb8, 0xa5);
pub const TEAL_TINT: Color32 = Color32::from_rgb(0x35, 0x47, 0x44);
pub const TEAL_ON: Color32 = Color32::from_rgb(0x20, 0x32, 0x2f);
pub const TEAL_EDGE: Color32 = Color32::from_rgb(0x2d, 0x6a, 0x61);
pub const TEAL_GLYPH: Color32 = Color32::from_rgb(0xcd, 0xee, 0xe8);
pub const ROW_ON: Color32 = Color32::from_rgb(0x27, 0x2e, 0x2d);
pub const TEAL_DARK: Color32 = Color32::from_rgb(0x21, 0x3f, 0x3a);
pub const TEAL_RIM: Color32 = Color32::from_rgb(0x15, 0x30, 0x2c);
pub const WAVE_BG: Color32 = Color32::from_rgb(0x26, 0x2e, 0x38);
pub const WAVE: Color32 = Color32::from_rgb(0xaa, 0xb1, 0x9c);
pub const SHADOW: Color32 = Color32::from_rgb(0x0d, 0x0d, 0x0d);
pub const AMBER: Color32 = Color32::from_rgb(0xd8, 0xa2, 0x3a);
const OFF_EDGE: Color32 = Color32::from_rgb(0x2d, 0x2d, 0x2d);
const CHECK_INK: Color32 = Color32::from_rgb(0x10, 0x20, 0x1d);
const SCROLL_HOVER: Color32 = Color32::from_rgb(0x45, 0x45, 0x45);
const SCROLL_HELD: Color32 = Color32::from_rgb(0x50, 0x50, 0x50);

pub const R_CONTROL: f32 = 2.0;
pub const R_TOOL: f32 = 4.0;
pub const PAD: f32 = 10.0;
pub const CONTROL_H: f32 = 24.0;
pub const BAND_H: f32 = 36.0;
pub const TOOLBAR_H: f32 = 33.0;
pub const RULER_H: f32 = 23.0;
pub const STATUS_H: f32 = 22.0;
pub const HSCROLL_H: f32 = 13.0;
pub const LEFT_W: f32 = 236.0;
pub const METER_W: f32 = 48.0;
pub const RAIL_W: f32 = 29.0;
pub const INSPECTOR_W: f32 = 268.0;
pub const TIMELINE_H: f32 = 319.0;

/// `text` laid out with `tracking` points between its letters, placed by `anchor` at `pos`.
pub fn spaced(p: &Painter, pos: Pos2, anchor: Align2, text: &str, font: FontId, tracking: f32, color: Color32) -> Rect {
    let mut job = LayoutJob::default();
    job.append(text, 0.0, TextFormat { font_id: font, extra_letter_spacing: tracking, color, ..Default::default() });
    let galley = p.layout_job(job);
    let r = anchor.anchor_size(pos, galley.size());
    p.galley(r.min, galley, color);
    r
}

/// A dashed outline inside `r`: 3 points of line, 2 of gap.
pub fn dashed_rect(p: &Painter, r: Rect, stroke: Stroke) {
    let r = r.shrink(stroke.width / 2.0);
    p.extend(Shape::dashed_line(&[r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()], stroke, 3.0, 2.0));
}

fn hair(p: &Painter) -> f32 {
    1.0f32.max(1.0 / p.pixels_per_point())
}

/// A rule one screen pixel thick (at least one point) whose top edge is `y`.
pub fn hline(p: &Painter, x: Rangef, y: f32, c: Color32) {
    p.rect_filled(Rect::from_x_y_ranges(x, y..=y + hair(p)), 0.0, c);
}

/// A rule one screen pixel thick (at least one point) whose left edge is `x`.
pub fn vline(p: &Painter, x: f32, y: Rangef, c: Color32) {
    p.rect_filled(Rect::from_x_y_ranges(x..=x + hair(p), y), 0.0, c);
}

/// A flat panel over `r`. Returns the rect for its content: 10 in from each side, 18
/// from the right when a scroll bar runs there.
pub fn panel(p: &Painter, r: Rect, scroll: bool) -> Rect {
    p.rect_filled(r, 0.0, PANEL);
    Rect::from_min_max(r.min + vec2(PAD, PAD), r.max - vec2(if scroll { 18.0 } else { PAD }, PAD))
}

/// Studio's scroll bar for the `ScrollArea`s shown in `ui`: solid, thin, grey, unfaded.
pub fn scroll_style(ui: &mut Ui) {
    let style = ui.style_mut();
    style.spacing.scroll = style::ScrollStyle { floating: false, bar_width: 6.0, bar_inner_margin: 2.0, bar_outer_margin: 1.0, handle_min_length: 24.0, fade: style::ScrollFadeStyle { strength: 0.0, ..Default::default() }, ..style::ScrollStyle::solid() };
    let widgets = &mut style.visuals.widgets;
    (widgets.inactive.bg_fill, widgets.hovered.bg_fill, widgets.active.bg_fill) = (SCROLL_V, SCROLL_HOVER, SCROLL_HELD);
    style.visuals.extreme_bg_color = PANEL;
}

pub fn button_w(ui: &Ui, glyph: &str, label: &str, chevron: bool) -> f32 {
    let glyph_w = if glyph.is_empty() { 0.0 } else { 18.0 };
    20.0 + glyph_w + text_w(ui, label, f(12.5)) + if chevron { 18.0 } else { 0.0 }
}

fn button_frame(ui: &Ui, r: Rect, salt: impl Salt, label: &str, kind: Kind) -> (Response, Color32) {
    let off = kind == Kind::Off;
    let resp = ui.interact(r, ui.scope_id().with(salt), if off { Sense::hover() } else { Sense::click() });
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, !off, label));
    let p = ui.painter();
    match kind {
        Kind::Plain => {
            p.rect_filled(r, 3.0, if resp.hovered() { CONTROL_HOVER } else { CONTROL });
            super::outline(p, r, 3.0, 1.0, EDGE);
        }
        Kind::Ghost if resp.hovered() => drop(p.rect_filled(r, 3.0, HOVER)),
        Kind::Ghost => {}
        Kind::Off => dashed_rect(p, r, Stroke::new(hair(p), OFF_EDGE)),
    }
    (resp, if off { OFF } else { TEXT })
}

/// A toolbar's `button`: a glyph drawn by `paint` about a centre 11 in, in the label's
/// ink, the label 25 in, and a chevron centred 9 from the right.
pub fn button_painted(ui: &Ui, r: Rect, salt: impl Salt, paint: impl FnOnce(&Painter, Pos2, Color32), label: &str, chevron: bool, kind: Kind) -> Response {
    let (resp, fg) = button_frame(ui, r, salt, label, kind);
    let (p, cy) = (ui.painter(), r.center().y);
    paint(p, pos2(r.left() + 11.0, cy), fg);
    p.text(pos2(r.left() + 25.0, cy - 1.0), Align2::LEFT_CENTER, label, f(12.5), fg);
    if chevron {
        p.text(pos2(r.right() - 9.0, cy), Align2::CENTER_CENTER, ico::DOWN, icon(8.0), if kind == Kind::Off { OFF } else { DIM });
    }
    resp
}

/// A toolbar's `button_painted` without a chevron that stays down while `on`, filled
/// like an active `tool_cell`. Returns its response; the caller flips the value.
pub fn toggle_painted(ui: &Ui, r: Rect, salt: impl Salt, paint: impl FnOnce(&Painter, Pos2, Color32), label: &str, on: bool) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, on, label));
    let p = ui.painter();
    if on {
        p.rect_filled(r, R_TOOL, TEAL_ON);
        super::outline(p, r, R_TOOL, 1.0, TEAL_EDGE);
    } else if resp.hovered() {
        p.rect_filled(r, 3.0, HOVER);
    }
    let (ink, cy) = (if on { TEAL_GLYPH } else { TEXT }, r.center().y);
    paint(p, pos2(r.left() + 11.0, cy), ink);
    p.text(pos2(r.left() + 25.0, cy - 1.0), Align2::LEFT_CENTER, label, f(12.5), ink);
    resp
}

/// A `button` whose glyph is drawn by `paint` about a centre 17 in, in the label's
/// ink, where a Segoe MDL2 glyph would sit.
pub fn button_drawn(ui: &Ui, r: Rect, salt: impl Salt, paint: impl FnOnce(&Painter, Pos2, Color32), label: &str, kind: Kind) -> Response {
    let (resp, fg) = button_frame(ui, r, salt, label, kind);
    let (p, cy) = (ui.painter(), r.center().y);
    paint(p, pos2(r.left() + 17.0, cy), fg);
    p.text(pos2(r.left() + 28.0, cy - 1.0), Align2::LEFT_CENTER, label, f(12.5), fg);
    resp
}

pub fn button(ui: &Ui, r: Rect, salt: impl Salt, glyph: &str, label: &str, chevron: bool, kind: Kind) -> Response {
    let off = kind == Kind::Off;
    let (resp, fg) = button_frame(ui, r, salt, label, kind);
    let p = ui.painter();
    let (mut x, cy) = (r.left() + PAD, r.center().y);
    if glyph == ico::DOT {
        p.circle_filled(pos2(r.left() + 18.0, cy), 5.0, super::ACCENT);
        x = r.left() + 28.0;
    } else if !glyph.is_empty() {
        p.text(pos2(r.left() + 12.0, cy), Align2::LEFT_CENTER, glyph, icon(12.0), fg);
        x = r.left() + 28.0;
    }
    if glyph.is_empty() && !chevron {
        p.text(pos2(r.center().x, cy - 1.0), Align2::CENTER_CENTER, label, f(12.5), fg);
    } else {
        p.text(pos2(x, cy - 1.0), Align2::LEFT_CENTER, label, f(12.5), fg);
    }
    if chevron {
        p.text(pos2(r.right() - PAD, cy), Align2::RIGHT_CENTER, ico::DOWN, icon(8.0), if off { OFF } else { DIM });
    }
    resp
}

pub fn icon_button(ui: &Ui, r: Rect, salt: impl Salt, glyph: &str) -> Response {
    icon_button_labeled(ui, r, salt, glyph, false, "")
}

/// An `icon_button` that is lit while `on` and tells assistive tools its `label`.
pub fn icon_button_labeled(ui: &Ui, r: Rect, salt: impl Salt, glyph: &str, on: bool, label: &str) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    if !label.is_empty() {
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    }
    if resp.hovered() {
        ui.painter().rect_filled(Rect::from_center_size(r.center(), Vec2::splat(r.width().min(r.height()))), R_CONTROL, HOVER);
    }
    let fg = match () {
        _ if on => TEXT_HI,
        _ if resp.hovered() => TEXT,
        _ => DIM,
    };
    ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph, icon(13.0), fg);
    resp
}

/// Equal cells side by side; the chosen one tinted teal with a teal bar under it.
/// Returns the newly picked option, if any.
pub fn segmented(ui: &Ui, r: Rect, salt: impl Salt, opts: &[&str], sel: usize) -> Option<usize> {
    let cells: Vec<(&str, &str)> = opts.iter().map(|o| (*o, *o)).collect();
    segments(ui, r, salt, &cells, f(12.5), sel)
}

/// `segmented` with a Segoe MDL2 glyph in each cell; each option is its glyph and the
/// label it gives assistive tools.
pub fn segmented_glyphs(ui: &Ui, r: Rect, salt: impl Salt, opts: &[(&str, &str)], sel: usize) -> Option<usize> {
    segments(ui, r, salt, opts, icon(13.0), sel)
}

fn segments(ui: &Ui, r: Rect, salt: impl Salt, opts: &[(&str, &str)], font: FontId, sel: usize) -> Option<usize> {
    let p = ui.painter();
    p.rect_filled(r, R_CONTROL, CONTROL);
    let inner = r.shrink(hair(p));
    let cell_w = inner.width() / opts.len().max(1) as f32;
    let mut hit = None;
    for (i, (o, label)) in opts.iter().enumerate() {
        let cell = Rect::from_min_size(pos2(inner.left() + i as f32 * cell_w, inner.top()), vec2(cell_w, inner.height()));
        let resp = ui.interact(cell, ui.scope_id().with((salt, i)), Sense::click());
        resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, i == sel, *label));
        if resp.clicked() {
            hit = Some(i);
        }
        if i == sel {
            p.rect_filled(cell, 0.0, TEAL_TINT);
            p.rect_filled(Rect::from_min_max(pos2(cell.left(), cell.bottom() - 2.0), cell.max), 0.0, TEAL);
        }
        if i > 0 {
            vline(p, cell.left(), inner.y_range(), RULE);
        }
        let fg = match () {
            _ if i == sel => TEXT_HI,
            _ if resp.hovered() => TEXT,
            _ => DIM,
        };
        p.text(cell.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, elide(ui, o, font.clone(), cell_w - 4.0), font.clone(), fg);
    }
    super::outline(p, r, R_CONTROL, 1.0, RULE);
    hit
}

/// A tab of `tabs`: its text, the count after it, and the label assistive tools read.
/// An `alert` tab is drawn in red.
pub struct Tab<'a> {
    pub text: &'a str,
    pub count: Option<usize>,
    pub label: String,
    pub alert: bool,
}

/// A row of tabs from the left of `r`, the chosen one underlined: `strong` tabs in
/// spaced capitals with a teal bar across the rule under `r`, the others (filter chips)
/// in plain text with a thin grey line. Returns the tab newly clicked, if any.
pub fn tabs(ui: &Ui, r: Rect, salt: impl Salt, items: &[Tab], sel: usize, strong: bool) -> Option<usize> {
    let p = ui.painter();
    let style = TabStyle::of(strong);
    let cy = r.center().y - 1.0;
    let gap = style.gap;
    let mut x = r.left() + style.inset;
    let mut hit = None;
    for (i, (tab, (text_w, count_w))) in items.iter().zip(tab_widths(p, items, &style)).enumerate().take(tabs_fitting(ui, r, items, strong)) {
        let count = tab.count.map(|n| n.to_string());
        let cell = Rect::from_x_y_ranges(x - gap / 2.0..=x + text_w + count_w + gap / 2.0, r.y_range());
        let resp = ui.interact(cell, ui.scope_id().with((salt, i)), Sense::click());
        resp.widget_info(|| WidgetInfo::selected(Role::Tab, true, i == sel, &tab.label));
        if resp.clicked() {
            hit = Some(i);
        }
        let ink = match () {
            _ if tab.alert => ACCENT,
            _ if i == sel => TEXT_HI,
            _ if resp.hovered() => TEXT,
            _ if strong => FAINT,
            _ => DIM,
        };
        let galley = p.layout_job(style.job(tab.text, ink));
        p.galley(pos2(x, cy - galley.size().y / 2.0), galley, ink);
        if let Some(n) = count {
            p.text(pos2(x + text_w + count_w, cy), Align2::RIGHT_CENTER, n, style.count_font.clone(), FAINT);
        }
        if i == sel {
            let under = Rangef::new(x, x + text_w + count_w);
            if strong {
                p.rect_filled(Rect::from_x_y_ranges(under, r.bottom() - 1.0..=r.bottom() + 1.0), 0.0, TEAL);
            } else {
                hline(p, under, r.bottom() - 1.0, DIM);
            }
        }
        x += text_w + count_w + gap;
    }
    hit
}

/// How many of `items`, from the first, `tabs` draws in `r`: the rest run past its
/// right edge and are left out.
pub fn tabs_fitting(ui: &Ui, r: Rect, items: &[Tab], strong: bool) -> usize {
    let style = TabStyle::of(strong);
    let mut x = r.left() + style.inset;
    tab_widths(ui.painter(), items, &style)
        .take_while(|(text_w, count_w)| {
            let fits = x + text_w + count_w <= r.right();
            x += text_w + count_w + style.gap;
            fits
        })
        .count()
}

/// How wide `tabs` would draw all of `items`: from the left of its row to the right of
/// the last tab's count.
pub fn tabs_w(ui: &Ui, items: &[Tab], strong: bool) -> f32 {
    let style = TabStyle::of(strong);
    let drawn: f32 = tab_widths(ui.painter(), items, &style).map(|(text_w, count_w)| text_w + count_w).sum();
    style.inset + drawn + style.gap * items.len().saturating_sub(1) as f32
}

struct TabStyle {
    font: FontId,
    count_font: FontId,
    gap: f32,
    tracking: f32,
    inset: f32,
    count_gap: f32,
}

impl TabStyle {
    fn of(strong: bool) -> Self {
        if strong {
            Self { font: sb(11.5), count_font: mono(10.5), gap: 18.0, tracking: 0.8, inset: 9.0, count_gap: 5.0 }
        } else {
            Self { font: f(12.0), count_font: mono(10.5), gap: 12.0, tracking: 0.0, inset: 7.0, count_gap: 3.0 }
        }
    }

    fn job(&self, text: &str, color: Color32) -> LayoutJob {
        let mut job = LayoutJob::default();
        job.append(text, 0.0, TextFormat { font_id: self.font.clone(), extra_letter_spacing: self.tracking, color, ..Default::default() });
        job
    }
}

fn tab_widths<'a>(p: &'a Painter, items: &'a [Tab], style: &'a TabStyle) -> impl Iterator<Item = (f32, f32)> + 'a {
    items.iter().map(move |tab| {
        let text_w = p.layout_job(style.job(tab.text, TEXT)).size().x;
        let count_w = tab.count.map_or(0.0, |n| style.count_gap + p.layout_no_wrap(n.to_string(), style.count_font.clone(), FAINT).size().x);
        (text_w, count_w)
    })
}

/// A search well: a magnifier, the text being typed (`hint` while empty) and an
/// optional key chip at its right. With a `clear` label, the chip gives way to an ×
/// that empties the well while it is typed in or holds text. Its text edit's id is
/// `Id::unique(salt)`, and it tells assistive tools its `label`.
pub fn field(ui: &mut Ui, r: Rect, salt: impl Salt, text: &mut String, hint: &str, label: &str, key: Option<&str>, clear: Option<&str>) -> Response {
    let id = Id::unique(salt);
    let p = ui.painter().clone();
    p.rect_filled(r, 3.0, WELL);
    super::outline(&p, r, 3.0, 1.0, RULE);
    glyph::search(&p, pos2(r.left() + 14.0, r.center().y), FAINT);
    let clearing = clear.filter(|_| !text.is_empty() || ui.memory(|m| m.has_focus(id)));
    let chip_left = match (clearing, key) {
        (Some(clear), _) => {
            let cell = Rect::from_center_size(pos2(r.right() - 13.0, r.center().y), vec2(18.0, 18.0));
            let resp = ui.interact(cell, id.with("clear"), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, clear));
            if resp.hovered() {
                p.rect_filled(cell, R_CONTROL, HOVER);
            }
            p.text(cell.center(), Align2::CENTER_CENTER, ico::CLOSE, icon(9.0), if resp.hovered() { TEXT } else { DIM });
            if resp.clicked() {
                text.clear();
            }
            cell.left() - 4.0
        }
        (None, Some(key)) => kbd(&p, pos2(r.right() - 6.0, r.center().y), Align2::RIGHT_CENTER, key).left() - 6.0,
        (None, None) => r.right() - 6.0,
    };
    let room = Rect::from_x_y_ranges(r.left() + 26.0..=chip_left, r.y_range());
    let mut child = ui.new_child(UiBuilder::new().max_rect(room).layout(Layout::left_to_right(Align::Center)));
    let edit = TextEdit::singleline(text).id(id).frame(Frame::NONE).margin(Margin::ZERO).hint_text(RichText::new(hint).font(f(12.0)).color(FAINT)).desired_width(room.width()).font(f(12.0)).text_color(TEXT);
    let resp = child.add(edit);
    ui.ctx().accesskit_node_builder(resp.id, |node| node.set_label(label));
    resp
}

/// A section's head across `ui`, 31 tall under a rule that runs across `rule`: a
/// chevron and the `title` in spaced capitals. A click folds or unfolds it. Returns its
/// response and whether it is open after this frame.
pub fn section(ui: &mut Ui, salt: impl Salt, title: &str, label: &str, open: bool, rule: Rangef) -> (Response, bool) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 31.0), Sense::hover());
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, open, label));
    let p = ui.painter();
    hline(p, rule, r.top() - 1.0, RULE);
    let cy = r.center().y;
    p.text(pos2(r.left() + 1.0, cy), Align2::LEFT_CENTER, if open { ico::DOWN } else { ico::RIGHT }, icon(8.0), if resp.hovered() { TEXT } else { CHEVRON });
    spaced(p, pos2(r.left() + 17.0, cy + 0.5), Align2::LEFT_CENTER, &title.to_uppercase(), sb(10.5), 1.0, if resp.hovered() { TEXT } else { DIM });
    let open = open != resp.clicked();
    (resp, open)
}

/// A cell of an icon rail: its glyph, lit with a teal bar at its left while `on`, and a
/// teal dot at the glyph's corner for a `badge`.
pub fn rail_item(ui: &Ui, r: Rect, salt: impl Salt, glyph: &str, on: bool, badge: bool, label: &str) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, on, label));
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(r, 0.0, HOVER);
    }
    if on {
        p.rect_filled(Rect::from_min_size(pos2(r.left(), r.center().y - 9.0), vec2(2.0, 18.0)), 1.0, TEAL);
    }
    let ink = match () {
        _ if on => TEXT_HI,
        _ if resp.hovered() => TEXT,
        _ => FAINT,
    };
    p.text(r.center(), Align2::CENTER_CENTER, glyph, icon(13.0), ink);
    if badge {
        p.circle_filled(r.center() + vec2(7.5, -7.0), 2.5, TEAL);
    }
    resp
}

/// A key chip, such as "Ctrl+I", placed by `anchor` at `pos`. Returns where it went.
pub fn kbd(p: &Painter, pos: Pos2, anchor: Align2, key: &str) -> Rect {
    let galley = p.layout_no_wrap(key.to_owned(), mono(10.5), TEXT_HI);
    let r = anchor.anchor_size(pos, vec2(galley.size().x + 8.0, 14.0));
    p.rect_filled(r, R_CONTROL, KBD);
    super::outline(p, r, R_CONTROL, 1.0, EDGE);
    p.galley(r.center() - galley.size() / 2.0, galley, TEXT_HI);
    r
}

/// A well that shows the current option and opens a list of all of them.
/// Returns the newly picked option, if any.
pub fn dropdown(ui: &Ui, r: Rect, salt: impl Salt, opts: &[&str], sel: usize) -> Option<usize> {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    dropdown_drawn(ui, &resp, r, opts, sel)
}

/// A `dropdown` that tells assistive technology what it chooses.
pub fn dropdown_labeled(ui: &Ui, r: Rect, salt: impl Salt, label: &str, opts: &[&str], sel: usize) -> Option<usize> {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, label));
    dropdown_drawn(ui, &resp, r, opts, sel)
}

fn dropdown_drawn(ui: &Ui, resp: &Response, r: Rect, opts: &[&str], sel: usize) -> Option<usize> {
    let p = ui.painter();
    p.rect_filled(r, 3.0, if resp.hovered() { CONTROL_HOVER } else { CONTROL });
    super::outline(p, r, 3.0, 1.0, RULE);
    let label = elide(ui, opts.get(sel).copied().unwrap_or_default(), f(12.5), r.width() - 30.0);
    p.text(pos2(r.left() + 9.0, r.center().y - 1.0), Align2::LEFT_CENTER, label, f(12.5), TEXT);
    p.text(pos2(r.right() - PAD, r.center().y), Align2::RIGHT_CENTER, ico::DOWN, icon(8.0), CHEVRON);
    popup(ui, resp, r, opts, sel)
}

/// A dropdown across the whole of `r` under its label, for a label too long to sit
/// beside it: the label in the top 18, the dropdown under it.
pub fn choice_wide(ui: &Ui, r: Rect, salt: impl Salt, label: &str, opts: &[&str], sel: usize, hint: &str) -> Option<usize> {
    ui.painter().text(pos2(r.left(), r.top() + 5.0), Align2::LEFT_CENTER, label, f(12.0), DIM);
    let well = Rect::from_min_size(pos2(r.left(), r.top() + 18.0), vec2(r.width(), CONTROL_H));
    let resp = ui.interact(well, ui.scope_id().with(salt), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, label));
    let picked = dropdown_drawn(ui, &resp, well, opts, sel);
    if !hint.is_empty() {
        resp.on_hover_text(hint);
    }
    picked
}

/// `kit::popup` in Studio's look: flat rows, the chosen one ticked in teal.
pub fn popup(ui: &Ui, resp: &Response, r: Rect, opts: &[&str], sel: usize) -> Option<usize> {
    popup_list(ui, resp, r, opts, &|i| i == sel, Skin::Studio, false)
}

/// `popup` for options that are each on or off, ticked while `on`. Returns the one
/// clicked; the caller flips it.
pub fn check_popup(ui: &Ui, resp: &Response, r: Rect, opts: &[&str], on: &[bool]) -> Option<usize> {
    popup_list(ui, resp, r, opts, &|i| on.get(i).copied().unwrap_or(false), Skin::Studio, false)
}

/// A cell of the timeline's toolbar, teal while `on`. `paint` draws its glyph about a
/// centre in an ink, as the `glyph` painters do.
pub fn tool_cell(ui: &Ui, r: Rect, salt: impl Salt, paint: impl FnOnce(&Painter, Pos2, Color32), on: bool, label: &str) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    let p = ui.painter();
    if on {
        p.rect_filled(r, R_TOOL, TEAL_ON);
        super::outline(p, r, R_TOOL, 1.0, TEAL_EDGE);
    } else if resp.hovered() {
        p.rect_filled(r, R_TOOL, HOVER);
    }
    let ink = match () {
        _ if on => TEAL_GLYPH,
        _ if resp.hovered() => TEXT,
        _ => DIM,
    };
    paint(p, r.center(), ink);
    resp
}

/// The upright rule between groups of a toolbar, at `x` across `y`.
pub fn divider(p: &Painter, x: f32, y: Rangef) {
    vline(p, x, y, EDGE);
}

/// A layer's outline over the viewer, `quad` its corners in order round it, drawn inside
/// `well`, with a square at each corner.
pub fn frame_box(p: &Painter, well: Rect, quad: [Pos2; 4]) {
    p.with_clip_rect(p.clip_rect().intersect(well)).add(Shape::closed_line(quad.to_vec(), Stroke::new(1.5, TEAL)));
    let ppp = p.pixels_per_point();
    for corner in quad {
        let corner = (corner * ppp).round() / ppp;
        for (half, fill) in [(6.0, TEAL_DARK), (5.0, TEAL), (4.0, TEAL_DARK), (3.0, VIEWER)] {
            p.rect_filled(Rect::from_center_size(corner, Vec2::splat(2.0 * half)), 0.0, fill);
        }
    }
}

/// A grey rail with a light knob, teal up to the knob when `fill`.
/// Returns `Some(new_val)` when dragged or clicked.
pub fn slider(ui: &Ui, r: Rect, salt: impl Salt, value: f32, lo: f32, hi: f32, fill: bool) -> Option<f32> {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click_and_drag());
    let span = (hi - lo).max(f32::EPSILON);
    let t = ((value - lo) / span).clamp(0.0, 1.0);
    let (y, x) = (r.center().y, lerp(r.left()..=r.right(), t));
    let p = ui.painter();
    p.rect_filled(Rect::from_x_y_ranges(r.x_range(), y - 2.0..=y + 2.0), 2.0, TRACK);
    if fill {
        p.rect_filled(Rect::from_x_y_ranges(r.left()..=x, y - 2.0..=y + 2.0), 2.0, TEAL);
    }
    p.circle(pos2(x, y), if resp.hovered() || resp.dragged() { 7.0 } else { 6.0 }, KNOB, Stroke::new(1.0, KNOB_RING));
    resp.interact_pointer_pos().map(|pos| lo + ((pos.x - r.left()) / r.width().max(1.0)).clamp(0.0, 1.0) * span)
}

/// A box at the left of row `r` with `label` after it; the whole row clicks.
/// Returns true when clicked; the caller flips the value.
pub fn checkbox(ui: &Ui, r: Rect, salt: impl Salt, on: bool, label: &str) -> bool {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, on, label));
    let p = ui.painter();
    let mark = Rect::from_min_size(pos2(r.left(), r.center().y - 6.5), vec2(13.0, 13.0));
    if on {
        p.rect_filled(mark, R_CONTROL, TEAL);
        p.text(mark.center(), Align2::CENTER_CENTER, ico::CHECK, icon(9.0), CHECK_INK);
    } else {
        p.rect_filled(mark, R_CONTROL, WELL);
        super::outline(p, mark, R_CONTROL, 1.0, if resp.hovered() { TICK } else { EDGE });
    }
    p.text(pos2(r.left() + 22.0, r.center().y - 1.0), Align2::LEFT_CENTER, label, f(12.5), TEXT);
    resp.clicked()
}

/// A flat horizontal scroll bar over `r` for a view `view_w` wide onto content
/// `content_w` wide, now scrolled to `offset`: a thumb to drag, a track to click and an
/// arrow at each end that steps 120 points. Returns the offset to scroll to when moved.
pub fn hscroll(ui: &Ui, r: Rect, salt: impl Salt, offset: f32, content_w: f32, view_w: f32, label: &str) -> Option<f32> {
    let id = ui.scope_id().with(salt);
    let most = (content_w - view_w).max(0.0);
    let track = Rangef::new(r.left() + 14.0, r.right() - 14.0);
    let thumb_w = (track.span() * (view_w / content_w.max(1.0)).min(1.0)).clamp(24.0f32.min(track.span()), track.span());
    let room = (track.span() - thumb_w).max(0.0);
    let left = track.min + if most > 0.0 { room * (offset / most).clamp(0.0, 1.0) } else { 0.0 };
    let cy = r.center().y;
    let thumb = Rect::from_x_y_ranges(left..=left + thumb_w, cy - 4.5..=cy + 4.5);
    let bar = ui.interact(Rect::from_x_y_ranges(r.left() + 12.0..=r.right() - 12.0, r.y_range()), id, Sense::click_and_drag());
    bar.widget_info(|| WidgetInfo::labeled(Role::ScrollBar, true, label));
    let back = ui.interact(Rect::from_x_y_ranges(r.left()..=r.left() + 12.0, r.y_range()), id.with("back"), Sense::click());
    let on = ui.interact(Rect::from_x_y_ranges(r.right() - 12.0..=r.right(), r.y_range()), id.with("on"), Sense::click());
    let p = ui.painter();
    p.rect_filled(r, 0.0, LANES);
    p.rect_filled(thumb, 4.5, if bar.dragged() || bar.hovered() && bar.hover_pos().is_some_and(|at| thumb.contains(at)) { TICK } else { SCROLL_H });
    for (hit, way) in [(&back, -1.0), (&on, 1.0)] {
        let tip = pos2(if way < 0.0 { r.left() + 1.5 } else { r.right() - 1.5 }, cy);
        let base = tip.x - way * 7.0;
        p.add(Shape::convex_polygon(vec![tip, pos2(base, cy - 4.5), pos2(base, cy + 4.5)], if hit.hovered() { DIM } else { SCROLL_H }, Stroke::NONE));
    }
    let to = |left: f32| if room > 0.0 { (left - track.min) / room * most } else { 0.0 };
    let mut next = None;
    if back.clicked() {
        next = Some(offset - 120.0);
    } else if on.clicked() {
        next = Some(offset + 120.0);
    } else if let Some(at) = bar.interact_pointer_pos().filter(|_| bar.is_pointer_button_down_on()) {
        if ui.input(|i| i.pointer.primary_pressed()) {
            let grab = if thumb.x_range().contains(at.x) { at.x - left } else { thumb_w / 2.0 };
            ui.data_mut(|data| data.insert_temp(id, grab));
        }
        let grab = ui.data(|data| data.get_temp::<f32>(id)).unwrap_or(thumb_w / 2.0);
        next = Some(to((at.x - grab).clamp(track.min, track.min + room)));
    }
    next.map(|x| x.clamp(0.0, most)).filter(|x| (x - offset).abs() > 0.01)
}

/// The decibels a meter's scale reaches down to, at the bottom of its bars.
const METER_FLOOR: f32 = -60.0;

/// A level from 0 to 1 in decibels, `None` for silence.
pub fn decibels(level: f32) -> Option<f32> {
    (level > 1e-5).then(|| 20.0 * level.log10())
}

const HOLD_FALL: f64 = 1.5;

const CLIPS_AT: f32 = -0.1;

fn meter_db(level: f32) -> f32 {
    decibels(level).map_or(METER_FLOOR, |db| db.max(METER_FLOOR))
}

/// What a meter keeps between frames for each of its two bars: its held peak in dB,
/// when that peak was last pushed up, and whether its clip light is on.
#[derive(Clone, Copy)]
pub struct MeterHold {
    peak: [f32; 2],
    since: [f64; 2],
    clipped: [bool; 2],
}

impl Default for MeterHold {
    fn default() -> Self {
        Self { peak: [METER_FLOOR; 2], since: [0.0; 2], clipped: [false; 2] }
    }
}

impl MeterHold {
    /// Takes in the `levels` (from 0 to 1) heard at `now`, in seconds: a level at or above
    /// a bar's held peak holds it there, and one over -0.1 dB turns its clip light on.
    pub fn tend(&mut self, levels: [f32; 2], now: f64) {
        let held = self.held(now);
        for (i, level) in levels.into_iter().enumerate() {
            let db = meter_db(level);
            if db > METER_FLOOR && db >= held[i].unwrap_or(METER_FLOOR) {
                (self.peak[i], self.since[i]) = (db, now);
            }
            self.clipped[i] |= db > CLIPS_AT;
        }
    }

    /// Each bar's held peak in dB at `now`, falling to the bottom of the scale over a
    /// second and a half; `None` once it is there.
    pub fn held(&self, now: f64) -> [Option<f32>; 2] {
        [0, 1].map(|i| {
            let fallen = ((now - self.since[i]) / HOLD_FALL).max(0.0) as f32;
            (fallen < 1.0 && self.peak[i] > METER_FLOOR).then(|| self.peak[i] + (METER_FLOOR - self.peak[i]) * fallen)
        })
    }

    fn falling(&self, levels: [f32; 2], now: f64) -> bool {
        self.held(now).into_iter().zip(levels).any(|(held, level)| held.is_some_and(|held| held > meter_db(level) + 0.05))
    }

    /// Whether each bar has gone over since its light was last cleared.
    pub fn clipped(&self) -> [bool; 2] {
        self.clipped
    }

    /// Turns both clip lights off.
    pub fn clear(&mut self) {
        self.clipped = [false; 2];
    }
}

fn meter_ink(db: f32) -> Color32 {
    if db > -1.0 {
        ACCENT
    } else if db > -6.0 {
        AMBER
    } else {
        TEAL
    }
}

/// The program meter in the column `r`: the dB scale, the clip lights (a click clears
/// them), two bars lit to `levels` (left, right, from 0 to 1) with their held peaks,
/// "L R" under them and the louder level in dB. `hold` takes the levels in at `now`, in
/// seconds.
pub fn meter_v(ui: &Ui, r: Rect, levels: [f32; 2], hold: &mut MeterHold, now: f64) {
    hold.tend(levels, now);
    let lights = Rect::from_x_y_ranges(r.left() + 25.0..=r.left() + 43.0, r.top() + 3.0..=r.top() + 17.0);
    if hold.clipped().contains(&true) {
        let resp = ui.interact(lights, ui.scope_id().with("meter-lights"), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Clear the clip lights"));
        if resp.on_hover_text("Clear the clip lights").clicked() {
            hold.clear();
        }
    }
    let held = hold.held(now);
    if hold.falling(levels, now) {
        ui.ctx().request_repaint();
    }
    let p = ui.painter();
    let (top, bottom) = (r.top() + 18.0, r.bottom() - 36.0);
    let y_of = |db: f32| lerp(top..=bottom, (db / METER_FLOOR).clamp(0.0, 1.0));
    for db in [0, -6, -12, -18, -24, -36, -48] {
        let y = y_of(db as f32);
        let label = if db == 0 { "0".to_owned() } else { format!("\u{2212}{}", -db) };
        p.text(pos2(r.left() + 19.0, y), Align2::RIGHT_CENTER, label, mono(9.5), DIM);
        hline(p, Rangef::new(r.left() + 21.0, r.left() + 24.0), y.round(), EDGE);
    }
    hline(p, Rangef::new(r.left() + 21.0, r.left() + 23.0), y_of(-3.0).round(), RULE);
    for (i, (bar_left, level)) in [r.left() + 27.0, r.left() + 35.0].into_iter().zip(levels).enumerate() {
        let x = Rangef::new(bar_left, bar_left + 6.0);
        p.rect_filled(Rect::from_x_y_ranges(x, r.top() + 7.0..=r.top() + 13.0), 0.0, if hold.clipped()[i] { ACCENT } else { CONTROL });
        p.rect_filled(Rect::from_x_y_ranges(x, top..=bottom), 0.0, CONTROL);
        if let Some(db) = decibels(level).filter(|db| *db > METER_FLOOR) {
            for (from, to, colour) in [(METER_FLOOR, -6.0, TEAL), (-6.0, -1.0, AMBER), (-1.0, 0.0, ACCENT)] {
                if db > from {
                    p.rect_filled(Rect::from_x_y_ranges(x, y_of(db.min(to))..=y_of(from)), 0.0, colour);
                }
            }
        }
        if let Some(db) = held[i] {
            let y = y_of(db).round();
            p.rect_filled(Rect::from_x_y_ranges(x, y - 1.0..=y + 1.0), 0.0, meter_ink(db));
        }
    }
    p.text(pos2(r.left() + 34.0, r.bottom() - 25.0), Align2::CENTER_CENTER, "L R", mono(9.5), DIM);
    let loudest = decibels(levels[0].max(levels[1])).map_or("\u{2212}\u{221e}".to_owned(), |db| format!("{db:.1}"));
    p.text(pos2(r.left() + 34.0, r.bottom() - 11.0), Align2::CENTER_CENTER, loudest, mono(9.5), DIM);
}

/// Glyphs Segoe MDL2 lacks or would not match, painted with 1.2 point strokes about a
/// centre `c`.
pub mod glyph {
    use eframe::egui::*;

    const W: f32 = 1.2;

    fn bar(p: &Painter, x: f32, c: Pos2, h: f32, ink: Color32) {
        p.line_segment([pos2(x, c.y - h / 2.0), pos2(x, c.y + h / 2.0)], Stroke::new(W, ink));
    }

    /// A solid triangle whose tip is at `tip`, pointing right when `way` is 1 and left when -1.
    fn arrow(p: &Painter, tip: Pos2, way: f32, w: f32, h: f32, ink: Color32) {
        let base = tip.x - way * w;
        p.add(Shape::convex_polygon(vec![tip, pos2(base, tip.y - h / 2.0), pos2(base, tip.y + h / 2.0)], ink, Stroke::NONE));
    }

    fn bracket(p: &Painter, x: f32, c: Pos2, way: f32, ink: Color32) {
        let (top, bottom, arm) = (c.y - 5.5, c.y + 5.5, x + way * 2.5);
        p.add(Shape::line(vec![pos2(arm, top), pos2(x, top), pos2(x, bottom), pos2(arm, bottom)], Stroke::new(W, ink)));
    }

    /// `[▸`, or `◂]` when `out`.
    pub fn mark(p: &Painter, c: Pos2, out: bool, ink: Color32) {
        let way = if out { -1.0 } else { 1.0 };
        bracket(p, c.x - way * 3.5, c, way, ink);
        arrow(p, pos2(c.x + way * 3.5, c.y), way, 4.0, 6.0, ink);
    }

    /// `|◀`, or `▶|` when `way` is 1.
    pub fn step(p: &Painter, c: Pos2, way: f32, ink: Color32) {
        bar(p, c.x + way * 3.0, c, 9.0, ink);
        arrow(p, pos2(c.x + way * 1.5, c.y), way, 4.5, 7.0, ink);
    }

    /// `|◀◀`, or `▶▶|` when `way` is 1.
    pub fn end(p: &Painter, c: Pos2, way: f32, ink: Color32) {
        bar(p, c.x + way * 5.0, c, 9.0, ink);
        arrow(p, pos2(c.x + way * 3.5, c.y), way, 4.0, 7.0, ink);
        arrow(p, pos2(c.x - way * 0.5, c.y), way, 4.0, 7.0, ink);
    }

    pub fn play(p: &Painter, c: Pos2, ink: Color32) {
        arrow(p, pos2(c.x + 4.5, c.y), 1.0, 8.0, 10.0, ink);
    }

    pub fn pause(p: &Painter, c: Pos2, ink: Color32) {
        for x in [c.x - 4.0, c.x + 1.5] {
            p.rect_filled(Rect::from_min_size(pos2(x, c.y - 5.0), vec2(2.5, 10.0)), 0.0, ink);
        }
    }

    /// A 3 by 3 lattice.
    pub fn lattice(p: &Painter, c: Pos2, ink: Color32) {
        let r = Rect::from_center_size(c, vec2(14.0, 13.0));
        let stroke = Stroke::new(W, ink);
        p.rect_stroke(r, 0.0, stroke, StrokeKind::Middle);
        for i in 1..3 {
            let t = i as f32 / 3.0;
            p.line_segment([pos2(lerp(r.x_range(), t), r.top()), pos2(lerp(r.x_range(), t), r.bottom())], stroke);
            p.line_segment([pos2(r.left(), lerp(r.y_range(), t)), pos2(r.right(), lerp(r.y_range(), t))], stroke);
        }
    }

    /// A Segoe MDL2 glyph as a painter, for `tool_cell`.
    pub fn mdl2(glyph: &str) -> impl FnOnce(&Painter, Pos2, Color32) + '_ {
        move |p, c, ink| {
            p.text(c, Align2::CENTER_CENTER, glyph, super::icon(13.0), ink);
        }
    }

    /// A horseshoe magnet, poles up.
    pub fn magnet(p: &Painter, c: Pos2, ink: Color32) {
        let stroke = Stroke::new(W, ink);
        let u = |half: f32| {
            let bend = c.y + 1.0;
            let mut points = vec![pos2(c.x - half, c.y - 5.5)];
            points.extend((0..=8).map(|i| {
                let a = std::f32::consts::PI * (1.0 - i as f32 / 8.0);
                pos2(c.x + half * a.cos(), bend + half * a.sin())
            }));
            points.push(pos2(c.x + half, c.y - 5.5));
            points
        };
        p.add(Shape::line(u(5.5), stroke));
        p.add(Shape::line(u(2.0), stroke));
        for way in [-1.0, 1.0] {
            p.line_segment([pos2(c.x + way * 2.0, c.y - 2.5), pos2(c.x + way * 5.5, c.y - 2.5)], stroke);
        }
    }

    /// A clip cut in two: a box each side of an upright line.
    pub fn split(p: &Painter, c: Pos2, ink: Color32) {
        let stroke = Stroke::new(W, ink);
        for way in [-1.0, 1.0] {
            let r = Rect::from_two_pos(pos2(c.x + way * 2.5, c.y - 4.0), pos2(c.x + way * 6.0, c.y + 4.0));
            p.rect_stroke(r, 0.0, stroke, StrokeKind::Middle);
        }
        bar(p, c.x, c, 13.0, ink);
    }

    /// Two frames held together by a short link.
    pub fn join(p: &Painter, c: Pos2, ink: Color32) {
        let stroke = Stroke::new(W, ink);
        for way in [-1.0, 1.0] {
            let r = Rect::from_two_pos(pos2(c.x + way * 2.5, c.y - 4.0), pos2(c.x + way * 6.0, c.y + 4.0));
            p.rect_stroke(r, 0.0, stroke, StrokeKind::Middle);
        }
        p.line_segment([pos2(c.x - 2.5, c.y), pos2(c.x + 2.5, c.y)], stroke);
    }

    /// A letter T standing on a foot.
    pub fn text(p: &Painter, c: Pos2, ink: Color32) {
        let stroke = Stroke::new(W, ink);
        p.add(Shape::line(vec![pos2(c.x - 4.5, c.y - 3.5), pos2(c.x - 4.5, c.y - 5.0), pos2(c.x + 4.5, c.y - 5.0), pos2(c.x + 4.5, c.y - 3.5)], stroke));
        bar(p, c.x, pos2(c.x, c.y + 0.25), 10.5, ink);
        p.line_segment([pos2(c.x - 2.0, c.y + 5.5), pos2(c.x + 2.0, c.y + 5.5)], stroke);
    }

    /// A link broken in two: its halves hooked at opposite corners, a tick at the others.
    pub fn unlink(p: &Painter, c: Pos2, ink: Color32) {
        let stroke = Stroke::new(W, ink);
        for way in [-1.0, 1.0] {
            let at = |x: f32, y: f32| pos2(c.x + way * x, c.y + way * y);
            p.add(Shape::line(vec![at(0.5, -1.5), at(0.5, -3.5), at(1.5, -4.5), at(4.5, -4.5), at(5.5, -3.5), at(5.5, -1.5), at(4.0, 0.0)], stroke));
            p.line_segment([at(-5.5, -5.5), at(-3.0, -3.0)], stroke);
        }
    }

    /// A marker's shield, pointing down.
    pub fn marker(p: &Painter, c: Pos2, ink: Color32) {
        let points = vec![pos2(c.x - 4.5, c.y - 5.5), pos2(c.x + 4.5, c.y - 5.5), pos2(c.x + 4.5, c.y + 1.5), pos2(c.x, c.y + 5.5), pos2(c.x - 4.5, c.y + 1.5)];
        p.add(Shape::closed_line(points, Stroke::new(W, ink)));
    }

    /// A metronome with its arm swung right.
    pub fn metronome(p: &Painter, c: Pos2, ink: Color32) {
        let stroke = Stroke::new(W, ink);
        p.add(Shape::closed_line(vec![pos2(c.x - 2.0, c.y - 5.5), pos2(c.x + 2.0, c.y - 5.5), pos2(c.x + 4.5, c.y + 5.5), pos2(c.x - 4.5, c.y + 5.5)], stroke));
        p.line_segment([pos2(c.x - 1.0, c.y + 3.0), pos2(c.x + 5.0, c.y - 5.0)], stroke);
    }

    /// Two axes with a line rising between them.
    pub fn graph(p: &Painter, c: Pos2, ink: Color32) {
        let stroke = Stroke::new(W, ink);
        p.add(Shape::line(vec![pos2(c.x - 5.0, c.y - 5.0), pos2(c.x - 5.0, c.y + 4.5), pos2(c.x + 5.5, c.y + 4.5)], stroke));
        p.line_segment([pos2(c.x - 3.5, c.y + 3.0), pos2(c.x + 4.5, c.y - 4.0)], stroke);
    }

    /// `|<->|`: fit to the width.
    pub fn fit(p: &Painter, c: Pos2, ink: Color32) {
        for way in [-1.0, 1.0] {
            bar(p, c.x + way * 6.0, c, 11.0, ink);
            arrow(p, pos2(c.x + way * 4.5, c.y), way, 3.0, 5.0, ink);
        }
        p.line_segment([pos2(c.x - 2.0, c.y), pos2(c.x + 2.0, c.y)], Stroke::new(W, ink));
    }

    /// A magnifier, its handle down to the right.
    pub fn search(p: &Painter, c: Pos2, ink: Color32) {
        let stroke = Stroke::new(W, ink);
        let lens = c - vec2(1.5, 1.5);
        p.circle_stroke(lens, 3.8, stroke);
        p.line_segment([lens + vec2(2.8, 2.8), c + vec2(4.5, 4.5)], stroke);
    }

    /// An arrow down into a tray.
    pub fn import(p: &Painter, c: Pos2, ink: Color32) {
        let stroke = Stroke::new(W, ink);
        bar(p, c.x, pos2(c.x, c.y - 2.5), 7.0, ink);
        p.add(Shape::line(vec![pos2(c.x - 3.0, c.y - 2.0), pos2(c.x, c.y + 1.0), pos2(c.x + 3.0, c.y - 2.0)], stroke));
        p.add(Shape::line(vec![pos2(c.x - 5.0, c.y + 2.0), pos2(c.x - 5.0, c.y + 5.0), pos2(c.x + 5.0, c.y + 5.0), pos2(c.x + 5.0, c.y + 2.0)], stroke));
    }

    /// Four corners of a frame.
    pub fn corners(p: &Painter, c: Pos2, ink: Color32) {
        let r = Rect::from_center_size(c, vec2(14.0, 13.0));
        for (corner, dx, dy) in [(r.left_top(), 1.0, 1.0), (r.right_top(), -1.0, 1.0), (r.left_bottom(), 1.0, -1.0), (r.right_bottom(), -1.0, -1.0)] {
            p.add(Shape::line(vec![corner + vec2(dx * 4.0, 0.0), corner, corner + vec2(0.0, dy * 4.0)], Stroke::new(W, ink)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_peak_falls_away_in_a_second_and_a_half_and_a_clip_light_waits_to_be_cleared() {
        let mut hold = MeterHold::default();
        assert_eq!(hold.held(0.0), [None; 2]);
        hold.tend([0.5, 0.0], 10.0);
        let peak = 20.0 * 0.5f32.log10();
        assert_eq!(hold.held(10.0), [Some(peak), None]);
        hold.tend([0.01, 0.0], 10.75);
        let halfway = hold.held(10.75)[0].unwrap();
        assert!((halfway - (peak + METER_FLOOR) / 2.0).abs() < 1e-3, "half fallen after 0.75 s: {halfway}");
        assert_eq!(hold.held(11.5), [None; 2]);
        assert_eq!(hold.clipped(), [false; 2]);
        hold.tend([0.2, 1.0], 12.0);
        hold.tend([0.0, 0.0], 13.0);
        assert_eq!(hold.clipped(), [false, true], "the light stays on after the level falls");
        hold.clear();
        assert_eq!(hold.clipped(), [false; 2]);
    }

    #[test]
    fn a_steady_level_holds_still_and_only_a_falling_peak_asks_for_frames() {
        let mut hold = MeterHold::default();
        for frame in 0..200 {
            let now = frame as f64 / 60.0;
            hold.tend([0.3, 0.3], now);
            assert!(!hold.falling([0.3, 0.3], now), "a steady level still asks for a frame at {now} s");
        }
        hold.tend([0.01, 0.3], 4.0);
        assert!(hold.falling([0.01, 0.3], 4.0));
        assert!(!hold.falling([0.0, 0.0], 6.0), "a fallen peak still asks for frames");
    }
}
