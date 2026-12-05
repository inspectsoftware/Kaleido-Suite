//! Studio's docked frame: the panels edge to edge under the top bar, split by 1px rules
//! that drag, the row under them that folds each side, and the status bar; the left
//! panel's Media tab; and what sits in its middle: the viewer, the program meter beside
//! it and the transport under it.
use super::*;
use crate::{
    doc::MediaAsset,
    kit::studio,
    media::{self, MenuPick},
    suite_state::{MediaFilter, MediaSort},
};

const SOUND_SWATCH: Color32 = Color32::from_rgb(0x1c, 0x30, 0x2c);

/// Where Studio's parts go inside the frame. The inspector is `None` while folded.
pub(super) struct StudioFrame {
    pub left: Rect,
    pub viewer: Rect,
    pub meter: Rect,
    pub rail: Rect,
    pub inspector: Option<Rect>,
    pub left_status: Rect,
    pub transport: Rect,
    pub right_status: Rect,
    pub timeline: Rect,
    pub status: Rect,
}

/// Lays Studio out in `f`, at the sizes its user dragged it to or the reference's, and
/// paints the panels, the chrome and the rules. The rules between the left panel and
/// the viewer, the viewer and the inspector, and the viewer and the timeline drag; a
/// double-click puts one back.
pub(super) fn studio_frame(ui: &mut Ui, f: Rect, s: &mut State) -> StudioFrame {
    let page = s.page.index();
    let [left_set, inspector_set, timeline_set] = s.layouts[page];
    let left_open = s.suite.media_panel_open || s.suite.mixer_open;
    let right_open = s.suite.inspector_panel_open || s.suite.scopes_open;
    let status = Rect::from_x_y_ranges(f.x_range(), f.bottom() - studio::STATUS_H..=f.bottom());
    let timeline_h = timeline_set.unwrap_or(studio::TIMELINE_H).clamp(150.0, (f.height() - 1.0 - studio::BAND_H - 1.0 - studio::RULER_H - 260.0).max(150.0));
    let timeline = Rect::from_x_y_ranges(f.x_range(), status.top() - 1.0 - timeline_h..=status.top() - 1.0);
    let band = Rect::from_x_y_ranges(f.x_range(), timeline.top() - 1.0 - studio::BAND_H..=timeline.top() - 1.0);
    let panels = Rangef::new(f.top() + 1.0, band.top() - 1.0);
    let mut left_w = if left_open { left_set.unwrap_or(studio::LEFT_W).clamp(180.0, if s.suite.mixer_open { 520.0 } else { 400.0 }) } else { studio::RAIL_W };
    let mut inspector_w = if right_open { inspector_set.unwrap_or(studio::INSPECTOR_W).clamp(240.0, 440.0) } else { 0.0 };
    let viewer_w = |left_w: f32, inspector_w: f32| f.width() - left_w - 2.0 - studio::METER_W - 1.0 - studio::RAIL_W - if right_open { inspector_w + 1.0 } else { 0.0 };
    let short = 320.0 - viewer_w(left_w, inspector_w);
    if short > 0.0 {
        let from_left = if left_open { short.min(left_w - 180.0).max(0.0) } else { 0.0 };
        left_w -= from_left;
        if right_open {
            inspector_w -= (short - from_left).min(inspector_w - 240.0).max(0.0);
        }
    }
    let left = Rect::from_x_y_ranges(f.left()..=f.left() + left_w, panels);
    let inspector = right_open.then(|| Rect::from_x_y_ranges(f.right() - inspector_w..=f.right(), panels));
    let rail_right = inspector.map_or(f.right(), |r| r.left() - 1.0);
    let rail = Rect::from_x_y_ranges(rail_right - studio::RAIL_W..=rail_right, panels);
    let meter = Rect::from_x_y_ranges(rail.left() - 1.0 - studio::METER_W..=rail.left() - 1.0, panels);
    let viewer = Rect::from_x_y_ranges(left.right() + 1.0..=meter.left() - 1.0, panels);

    let through_band = Rangef::new(panels.min, band.bottom());
    let mut dividers = vec![(Rect::from_x_y_ranges(f.x_range(), timeline.top() - 1.0..=timeline.top()), 2, timeline_h, -1.0)];
    if left_open {
        dividers.push((Rect::from_x_y_ranges(left.right()..=left.right() + 1.0, through_band), 0, left_w, 1.0));
    }
    if right_open {
        dividers.push((Rect::from_x_y_ranges(rail.left() - 1.0..=rail.left(), through_band), 1, inspector_w, -1.0));
    }
    let mut lit = [false; 3];
    for (rule, slot, size, way) in dividers {
        let across = slot == 2;
        let handle = ui.interact(rule.expand2(if across { vec2(0.0, 3.0) } else { vec2(3.0, 0.0) }), ui.scope_id().with(("suite-divider", page, slot)), Sense::click_and_drag());
        if handle.hovered() || handle.dragged() {
            ui.ctx().set_cursor_icon(if across { CursorIcon::ResizeVertical } else { CursorIcon::ResizeHorizontal });
            lit[slot] = true;
        }
        let moved = if across { handle.drag_delta().y } else { handle.drag_delta().x };
        if moved != 0.0 {
            s.layouts[page][slot] = Some(size + moved * way);
        }
        if handle.double_clicked() {
            s.layouts[page][slot] = None;
        }
    }

    let p = ui.painter();
    p.rect_filled(f, 0.0, studio::PANEL);
    for chrome in [band, status, meter, rail] {
        p.rect_filled(chrome, 0.0, studio::CHROME);
    }
    if !left_open {
        p.rect_filled(left, 0.0, studio::CHROME);
    }
    let rule = |slot: usize| if lit[slot] { studio::TEAL } else { studio::RULE };
    studio::hline(p, f.x_range(), f.top(), studio::RULE);
    studio::hline(p, f.x_range(), band.top() - 1.0, studio::RULE);
    studio::hline(p, f.x_range(), timeline.top() - 1.0, rule(2));
    studio::hline(p, f.x_range(), status.top() - 1.0, studio::RULE);
    studio::vline(p, left.right(), through_band, rule(0));
    studio::vline(p, meter.left() - 1.0, panels, studio::RULE);
    studio::vline(p, rail.left() - 1.0, through_band, rule(1));
    if right_open {
        studio::vline(p, rail.right(), panels, studio::RULE);
    }

    StudioFrame {
        left,
        viewer,
        meter,
        rail,
        inspector,
        left_status: Rect::from_x_y_ranges(left.x_range(), band.y_range()),
        transport: Rect::from_x_y_ranges(viewer.left()..=meter.right(), band.y_range()),
        right_status: Rect::from_x_y_ranges(rail.left()..=f.right(), band.y_range()),
        timeline,
        status,
    }
}

/// The viewer filling the screen `full`: the picture above the transport's row.
pub(super) fn full_screen_frame(ui: &Ui, full: Rect) -> (Rect, Rect) {
    let transport = Rect::from_x_y_ranges(full.x_range(), full.bottom() - studio::BAND_H..=full.bottom());
    let p = ui.painter();
    p.rect_filled(transport, 0.0, studio::CHROME);
    studio::hline(p, full.x_range(), transport.top() - 1.0, studio::RULE);
    (Rect::from_x_y_ranges(full.x_range(), full.top()..=transport.top() - 1.0), transport)
}

/// A small glyph that clicks, lit on hover, telling assistive tools its `label`.
fn glyph_button(ui: &Ui, centre: Pos2, salt: &str, glyph: &str, size: f32, label: &str) -> Response {
    let r = Rect::from_center_size(centre, vec2(20.0, 20.0));
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    if resp.hovered() {
        ui.painter().rect_filled(r, studio::R_CONTROL, studio::HOVER);
    }
    ui.painter().text(centre, Align2::CENTER_CENTER, glyph, icon(size), if resp.hovered() { studio::TEXT } else { studio::DIM });
    resp
}

/// The folded left panel: a rail whose items open it on Media, Effects or the mixer.
pub(super) fn left_rail(ui: &Ui, r: Rect, s: &mut State) {
    let items = [(ico::FOLDER, "Open the media panel", "Media", Some(LeftTab::Media)), (ico::EFFECTS, "Open the effects panel", "Effects", Some(LeftTab::Effects)), (ico::SOUND, "Open the mixer panel", "Mixer", None)];
    for (i, (glyph, label, hint, tab)) in items.into_iter().enumerate() {
        let cell = Rect::from_center_size(pos2(r.center().x, r.top() + 20.0 + 28.0 * i as f32), vec2(r.width(), 28.0));
        if studio::icon_button_labeled(ui, cell, ("left-rail", i), glyph, false, label).on_hover_text(hint).clicked() {
            match tab {
                Some(tab) => open_left_tab(s, tab),
                None => s.suite.mixer_open = true,
            }
        }
    }
}

fn open_left_tab(s: &mut State, tab: LeftTab) {
    s.suite.left_tab = tab;
    s.suite.media_panel_open = true;
    s.suite.mixer_open = false;
}

/// The open left panel: its Media and Effects tabs, and the Mixer tab while the mixer is
/// open, over what the shown one holds.
pub(super) fn studio_left(ui: &mut Ui, r: Rect, s: &mut State) {
    ui.painter().rect_filled(r, 0.0, studio::PANEL);
    let mixer = s.suite.mixer_open;
    let row = Rect::from_x_y_ranges(r.x_range(), r.top()..=r.top() + 29.0);
    let mut kinds = vec![Some(LeftTab::Media), Some(LeftTab::Effects)];
    let mut tabs = vec![
        studio::Tab { text: "MEDIA", count: Some(s.suite.project().doc.media.len()), label: "Media tab".to_owned(), alert: false },
        studio::Tab { text: "EFFECTS", count: Some(library_items(s).len()), label: "Effects tab".to_owned(), alert: false },
    ];
    if mixer {
        kinds.push(None);
        tabs.push(studio::Tab { text: "MIXER", count: None, label: "Mixer tab".to_owned(), alert: false });
        let beside_close = row.with_max_x(row.right() - 24.0);
        if studio::tabs_fitting(ui, beside_close, &tabs, true) < tabs.len() {
            tabs.iter_mut().for_each(|tab| tab.count = None);
        }
        if studio::tabs_fitting(ui, beside_close, &tabs, true) < tabs.len() {
            kinds.remove(1);
            tabs.remove(1);
        }
    }
    let shown = if mixer { None } else { Some(s.suite.left_tab) };
    let sel = kinds.iter().position(|kind| *kind == shown).unwrap_or(0);
    studio::hline(ui.painter(), r.x_range(), r.top() + 29.0, studio::RULE);
    if let Some(Some(tab)) = studio::tabs(ui, row, "studio-left-tabs", &tabs, sel, true).map(|i| kinds[i]) {
        open_left_tab(s, tab);
    }
    if mixer {
        let x = (row.left() + studio::tabs_w(ui, &tabs, true) + 12.0).min(row.right() - 12.0);
        if glyph_button(ui, pos2(x, row.center().y - 1.0), "studio-mixer-close", ico::CLOSE, 8.0, "Close the mixer").on_hover_text("Close the mixer").clicked() {
            s.suite.mixer_open = false;
        }
    }
    match () {
        _ if mixer => mixer_panel(ui, Rect::from_x_y_ranges(r.x_range(), r.top() + 30.0..=r.bottom()), s),
        _ if s.suite.left_tab == LeftTab::Effects => effects_tab(ui, r, s),
        _ => media_tab(ui, r, s),
    }
}

fn effects_tab(ui: &mut Ui, r: Rect, s: &mut State) {
    let band = |from: f32, to: f32| Rect::from_x_y_ranges(r.x_range(), r.top() + from..=r.top() + to);
    for y in [63.0, 89.0] {
        studio::hline(ui.painter(), r.x_range(), r.top() + y, studio::RULE);
    }
    let tools = band(30.0, 63.0);
    studio::field(ui, Rect::from_x_y_ranges(tools.left() + 5.0..=tools.right() - 30.0, tools.top() + 6.0..=tools.top() + 29.0), "studio-library-search", &mut s.suite.library_search, "Search", "Search effects", None, None);
    let more = studio::icon_button_labeled(ui, Rect::from_center_size(pos2(tools.right() - 15.0, tools.top() + 17.0), vec2(22.0, 24.0)), "studio-library-more", ico::MORE, false, "More effects options");
    let mut keep = false;
    Popup::menu(&more).show(|ui| {
        keep = ui.button("Keep the clip's effects").on_hover_text(KEEP_EFFECTS_HINT).clicked();
    });
    if keep {
        keep_effects(s);
    }
    let items = library_items(s);
    library_chips(ui, band(64.0, 89.0), s, &items);
    let (query, only) = (s.suite.library_search.clone(), s.suite.library_section);
    library_list(ui, Rect::from_x_y_ranges(r.x_range(), r.top() + 90.0..=r.bottom()), s, &query, only);
}

fn library_chips(ui: &mut Ui, row: Rect, s: &mut State, items: &[(LibSection, Treatment)]) {
    let order = [LibSection::Looks, LibSection::Effects, LibSection::Transitions, LibSection::TextMotion, LibSection::Plugins, LibSection::Presets];
    let mut chips = vec![(None, "All", items.len())];
    chips.extend(order.into_iter().map(|section| (Some(section), section.short(), items.iter().filter(|(s, _)| *s == section).count())).filter(|(_, _, n)| *n > 0));
    let sel = chips.iter().position(|(section, _, _)| *section == s.suite.library_section).unwrap_or_else(|| {
        s.suite.library_section = None;
        0
    });
    let tabs: Vec<studio::Tab> = chips.iter().map(|(_, name, n)| studio::Tab { text: name, count: Some(*n), label: format!("{name} in the library"), alert: false }).collect();
    let wide = studio::tabs_w(ui, &tabs, false) + 7.0;
    let mut child = ui.new_child(UiBuilder::new().max_rect(row));
    child.style_mut().always_scroll_the_only_direction = true;
    let picked = ScrollArea::horizontal().id_salt("studio-library-chips").scroll_bar_visibility(scroll_area::ScrollBarVisibility::AlwaysHidden).auto_shrink(false).show(&mut child, |ui| {
        let (cell, _) = ui.allocate_exact_size(vec2(wide.max(row.width()), row.height()), Sense::hover());
        studio::tabs(ui, cell, "studio-library-chips", &tabs, sel, false)
    });
    let (offset, overflow) = (picked.state.clamped_offset().x, picked.content_size.x - picked.inner_rect.width());
    let p = ui.painter_at(row);
    let cue = 14.0;
    if offset > 0.5 {
        p.rect_filled(row.with_max_x(row.left() + cue), 0.0, studio::PANEL);
        fade(&p, row.with_min_x(row.left() + cue), studio::PANEL, Align2::LEFT_CENTER, 24.0);
        p.text(pos2(row.left() + cue / 2.0, row.center().y), Align2::CENTER_CENTER, ico::LEFT, icon(8.0), studio::CHEVRON);
    }
    if overflow - offset > 0.5 {
        p.rect_filled(row.with_min_x(row.right() - cue), 0.0, studio::PANEL);
        fade(&p, row.with_max_x(row.right() - cue), studio::PANEL, Align2::RIGHT_CENTER, 24.0);
        p.text(pos2(row.right() - cue / 2.0, row.center().y), Align2::CENTER_CENTER, ico::RIGHT, icon(8.0), studio::CHEVRON);
    }
    if let Some(picked) = picked.inner {
        s.suite.library_section = chips[picked].0;
    }
}

fn media_tab(ui: &mut Ui, r: Rect, s: &mut State) {
    let band = |from: f32, to: f32| Rect::from_x_y_ranges(r.x_range(), r.top() + from..=r.top() + to);
    for y in [63.0, 89.0, 111.0] {
        studio::hline(ui.painter(), r.x_range(), r.top() + y, studio::RULE);
    }
    media_tools(ui, band(30.0, 63.0), s);
    media_chips(ui, band(64.0, 89.0), s);
    if !s.suite.media_grid {
        media_heads(ui, band(90.0, 111.0), s);
    }
    media_files(ui, Rect::from_x_y_ranges(r.x_range(), r.top() + 112.0..=r.bottom()), s);
}

fn import_key(s: &State) -> Option<String> {
    s.keys.chords(Command::Import).first().map(|chord| chord.text())
}

fn media_tools(ui: &mut Ui, row: Rect, s: &mut State) {
    let well = |x: Rangef| Rect::from_x_y_ranges(x, row.top() + 6.0..=row.top() + 29.0);
    studio::field(ui, well(Rangef::new(row.left() + 5.0, row.right() - 112.0)), "studio-media-search", &mut s.suite.media_search, "Search", "Search media", None, None);
    let cy = row.top() + 17.0;
    let hint = import_key(s).map_or_else(|| "Import videos, photos or sound".to_owned(), |key| format!("Import videos, photos or sound ({key})"));
    if studio::tool_cell(ui, Rect::from_center_size(pos2(row.right() - 96.0, cy), vec2(24.0, 24.0)), "studio-media-import", studio::glyph::import, false, "Import media").on_hover_text(hint).clicked() {
        s.actions.push(Action::ImportMedia);
    }
    let views = [(ico::LIST, "List view"), (ico::GRID, "Grid view")];
    if let Some(view) = studio::segmented_glyphs(ui, well(Rangef::new(row.right() - 81.0, row.right() - 31.0)), "studio-media-view", &views, usize::from(s.suite.media_grid)) {
        s.suite.media_grid = view == 1;
    }
    let more = studio::icon_button_labeled(ui, Rect::from_center_size(pos2(row.right() - 15.0, cy), vec2(22.0, 24.0)), "studio-media-more", ico::MORE, false, "More media options");
    Popup::menu(&more).show(|ui| {
        ui.menu_button("Sort", |ui| {
            for sort in [MediaSort::Bin, MediaSort::Name, MediaSort::Length, MediaSort::Kind] {
                if ui.radio(s.suite.media_sort == sort, sort.name()).clicked() {
                    s.suite.media_sort = sort;
                    ui.close();
                }
            }
        });
        if ui.button("Make proxies").on_hover_text("Lighter copies of the videos for a smooth preview; exports still use the files themselves").clicked() {
            s.actions.push(Action::MakeProxies);
        }
        let mut using = s.suite.project().use_proxies;
        if ui.checkbox(&mut using, "Use proxies").clicked() {
            s.suite.project_mut().use_proxies = using;
            s.suite.mark_dirty();
        }
        ui.separator();
        if ui.button("Show in the Media page").clicked() {
            s.page = Page::Media;
        }
    });
}

fn media_chips(ui: &Ui, row: Rect, s: &mut State) {
    let doc = &s.suite.project().doc;
    let mut chips = vec![(MediaFilter::All, "All", doc.media.len())];
    for (kind, name) in [(MediaKind::Video, "Video"), (MediaKind::Photo, "Photo"), (MediaKind::Audio, "Sound")] {
        chips.push((MediaFilter::Kind(kind), name, doc.media.iter().filter(|m| m.kind == kind).count()));
    }
    chips.push((MediaFilter::Unused, "Not used", crate::shell::unused_media(doc)));
    chips.push((MediaFilter::Missing, "Missing", doc.media.iter().filter(|m| s.suite.missing.contains(&m.path)).count()));
    chips.retain(|(filter, _, n)| *filter == MediaFilter::All || *filter == s.suite.media_filter || *n > 0);
    fn as_tabs<'a>(chips: &[(MediaFilter, &'a str, usize)]) -> Vec<studio::Tab<'a>> {
        chips.iter().map(|(filter, name, n)| studio::Tab { text: name, count: Some(*n), label: format!("{name} files"), alert: *filter == MediaFilter::Missing }).collect()
    }
    let first_to_go = [MediaFilter::Kind(MediaKind::Audio), MediaFilter::Kind(MediaKind::Photo), MediaFilter::Kind(MediaKind::Video), MediaFilter::Unused];
    for filter in first_to_go {
        if studio::tabs_fitting(ui, row, &as_tabs(&chips), false) == chips.len() {
            break;
        }
        if filter != s.suite.media_filter {
            chips.retain(|(f, _, _)| *f != filter);
        }
    }
    let shown = studio::tabs_fitting(ui, row, &as_tabs(&chips), false);
    let sel = chips.iter().take(shown).position(|(filter, _, _)| *filter == s.suite.media_filter).unwrap_or_else(|| {
        s.suite.media_filter = MediaFilter::All;
        0
    });
    let tabs = as_tabs(&chips);
    if let Some(picked) = studio::tabs(ui, row, "studio-media-chips", &tabs, sel, false) {
        s.suite.media_filter = chips[picked].0;
    }
}

fn media_heads(ui: &Ui, row: Rect, s: &mut State) {
    let cy = row.center().y;
    let heads = [
        (MediaSort::Name, "Name", "Sort by name", row.left() + 43.0, Align2::LEFT_CENTER, ico::UP),
        (MediaSort::Length, "Length", "Sort by length", row.right() - 66.0, Align2::RIGHT_CENTER, ico::DOWN),
        (MediaSort::Kind, "Format", "Sort by format", row.right() - 8.0, Align2::RIGHT_CENTER, ico::UP),
    ];
    for (sort, text, label, x, anchor, caret) in heads {
        let w = text_w(ui, text, f(11.0));
        let cell = anchor.anchor_size(pos2(x, cy), vec2(w, row.height()));
        let resp = ui.interact(cell.expand2(vec2(4.0, 0.0)), ui.scope_id().with(("studio-media-head", text)), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
        let on = s.suite.media_sort == sort;
        let p = ui.painter();
        p.text(pos2(x, cy - 1.0), anchor, text, f(11.0), if on || resp.hovered() { studio::TEXT } else { studio::FAINT });
        if on {
            let at = if anchor == Align2::LEFT_CENTER { cell.right() + 7.0 } else { cell.left() - 7.0 };
            p.text(pos2(at, cy), Align2::CENTER_CENTER, caret, icon(7.0), studio::DIM);
        }
        if resp.clicked() {
            s.suite.media_sort = sort;
        }
    }
}

fn uses(doc: &Doc, asset: &MediaAsset) -> usize {
    match asset.kind {
        MediaKind::Audio => doc.audio_clips().filter(|c| c.path == asset.path).count(),
        _ => doc.video_clips().filter(|c| c.asset_id == asset.id).count(),
    }
}

fn format_of(asset: &MediaAsset, missing: bool) -> (String, Color32) {
    let format = match asset.kind {
        _ if missing => return ("Missing".to_owned(), ACCENT),
        MediaKind::Video if asset.size.1 >= 2160 => "4K".to_owned(),
        MediaKind::Video if asset.size.1 > 0 => format!("{}p", asset.size.1),
        MediaKind::Video => "Video".to_owned(),
        MediaKind::Photo => format!("{}×{}", asset.size.0, asset.size.1),
        MediaKind::Audio => "Sound".to_owned(),
    };
    (format, studio::DIM)
}

fn file_picture(p: &Painter, r: Rect, s: &State, asset: &MediaAsset, rad: f32) {
    if asset.kind != MediaKind::Audio {
        match s.suite.thumbs.get(&asset.path) {
            Some(texture) => kit::cover(p, r, texture, rad),
            None => drop(p.rect_filled(r, rad, Color32::BLACK)),
        }
        return;
    }
    p.rect_filled(r, rad, SOUND_SWATCH);
    match s.suite.waveforms.get(&(asset.path.clone(), 0)).filter(|peaks| !peaks.is_empty()) {
        Some(peaks) => {
            let columns = ((r.width() - 4.0) / 2.0).floor().max(1.0) as usize;
            for i in 0..columns {
                let loud = peaks[(i * peaks.len() / columns).min(peaks.len() - 1)].min(1.0);
                let x = r.left() + 2.5 + i as f32 * 2.0;
                let h = (loud * (r.height() / 2.0 - 2.0)).max(0.5);
                p.line_segment([pos2(x, r.center().y - h), pos2(x, r.center().y + h)], Stroke::new(1.0, studio::TEAL));
            }
        }
        None => drop(p.text(r.center(), Align2::CENTER_CENTER, ico::MUSIC, icon((r.height() * 0.55).min(16.0)), studio::TEXT)),
    }
}

#[derive(Default)]
struct FileHits {
    clicked: Option<u64>,
    opened: Option<u64>,
    dragged: Option<u64>,
    menu: Option<(u64, MenuPick)>,
}

impl FileHits {
    fn read(&mut self, resp: &Response, s: &State, asset: &MediaAsset, bins: &[String]) {
        if resp.double_clicked() {
            self.opened = Some(asset.id);
        } else if resp.clicked() {
            self.clicked = Some(asset.id);
        }
        if resp.drag_started() {
            self.dragged = Some(asset.id);
        }
        resp.context_menu(|ui| {
            if let Some(pick) = media::tile_menu(ui, s, asset, bins) {
                self.menu = Some((asset.id, pick));
                ui.close();
            }
        });
    }
}

const FILE_HINT: &str = "Click to choose, Ctrl+click to choose more, double-click to open in the Source monitor, drag onto the timeline, right-click for more";

fn media_files(ui: &mut Ui, r: Rect, s: &mut State) {
    let shown = media::shown(s);
    let bins: Vec<String> = s.suite.project().doc.media.iter().filter_map(|m| m.bin.clone()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let adding = ui.input(|i| i.modifiers.ctrl || i.modifiers.shift);
    let mut hits = FileHits::default();
    let mut import = false;
    let mut child = ui.new_child(UiBuilder::new().max_rect(r));
    studio::scroll_style(&mut child);
    child.spacing_mut().item_spacing = Vec2::ZERO;
    ScrollArea::vertical().id_salt("studio-media-list").auto_shrink(false).show(&mut child, |ui| {
        let w = ui.available_width();
        if s.suite.media_grid {
            file_grid(ui, w, s, &shown, &bins, &mut hits);
        } else {
            for asset in &shown {
                let (row, _) = ui.allocate_exact_size(vec2(w, 32.0), Sense::hover());
                let resp = ui.interact(row, ui.scope_id().with(("studio-media-row", asset.id)), Sense::click_and_drag());
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{} in Media", asset.name)));
                file_row(ui, row, &resp, s, asset);
                hits.read(&resp.on_hover_text(FILE_HINT), s, asset, &bins);
            }
        }
        let (below, _) = ui.allocate_exact_size(vec2(w, 8.0 + 31.0 + 8.0), Sense::hover());
        import = drop_zone(ui, Rect::from_min_max(below.min + vec2(6.0, 8.0), below.max - vec2(6.0, 8.0)), s);
    });
    if let Some(id) = hits.opened {
        media::open_in_source(s, id);
    } else if let Some(id) = hits.clicked {
        media::choose(s, id, adding);
    }
    if let Some(id) = hits.dragged {
        s.suite.dragging_asset = Some(id);
    }
    if let Some((id, pick)) = hits.menu {
        media::apply_pick(s, id, pick);
    }
    if import {
        s.actions.push(Action::ImportMedia);
    }
}

fn file_row(ui: &Ui, row: Rect, resp: &Response, s: &State, asset: &MediaAsset) {
    let p = ui.painter();
    let fill = Rect::from_x_y_ranges(row.x_range(), row.top() + 2.0..=row.bottom());
    if s.suite.media_chosen.contains(&asset.id) {
        p.rect_filled(fill, 0.0, studio::ROW_ON);
    } else if resp.hovered() {
        p.rect_filled(fill, 0.0, studio::HOVER);
    }
    let cy = row.top() + 17.0;
    file_picture(p, Rect::from_min_size(pos2(row.left() + 5.0, cy - 9.5), vec2(30.0, 19.0)), s, asset, 2.0);
    let used = p.text(pos2(row.right() - 110.0, cy - 1.0), Align2::RIGHT_CENTER, format!("{}×", uses(&s.suite.project().doc, asset)), f(10.5), studio::FAINT);
    let name_x = row.left() + 43.0;
    p.text(pos2(name_x, cy - 1.0), Align2::LEFT_CENTER, elide(ui, &asset.name, f(12.5), (used.left() - 8.0 - name_x).max(0.0)), f(12.5), studio::TEXT);
    if asset.kind != MediaKind::Photo {
        p.text(pos2(row.right() - 66.0, cy - 1.0), Align2::RIGHT_CENTER, media::clock(asset.duration), mono(11.5), studio::DIM);
    }
    let (format, ink) = format_of(asset, s.suite.missing.contains(&asset.path));
    p.text(pos2(row.right() - 8.0, cy - 1.0), Align2::RIGHT_CENTER, format, mono(11.5), ink);
}

fn file_grid(ui: &mut Ui, w: f32, s: &State, shown: &[MediaAsset], bins: &[String], hits: &mut FileHits) {
    let (pad, gap) = (5.0, 6.0);
    let cols = (w / 110.0).floor().max(1.0) as usize;
    let tile_w = (w - 2.0 * pad - gap * (cols as f32 - 1.0)) / cols as f32;
    let pic_h = tile_w * 9.0 / 16.0;
    for line in shown.chunks(cols) {
        let (band, _) = ui.allocate_exact_size(vec2(w, 6.0 + pic_h + 22.0), Sense::hover());
        for (i, asset) in line.iter().enumerate() {
            let tile = Rect::from_min_size(pos2(band.left() + pad + i as f32 * (tile_w + gap), band.top() + 6.0), vec2(tile_w, pic_h + 22.0));
            let resp = ui.interact(tile, ui.scope_id().with(("studio-media-tile", asset.id)), Sense::click_and_drag());
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{} in Media", asset.name)));
            let pic = Rect::from_min_size(tile.min, vec2(tile_w, pic_h));
            let p = ui.painter();
            file_picture(p, pic, s, asset, 3.0);
            let missing = s.suite.missing.contains(&asset.path);
            let used = uses(&s.suite.project().doc, asset);
            if used > 0 {
                let badge = p.layout_no_wrap(format!("{used}×"), f(10.5), studio::TEXT);
                let plate = Rect::from_min_size(pos2(pic.right() - badge.size().x - 11.0, pic.top() + 3.0), vec2(badge.size().x + 8.0, 15.0));
                p.rect_filled(plate, studio::R_CONTROL, Color32::from_black_alpha(215));
                p.galley(plate.center() - badge.size() / 2.0, badge, studio::TEXT);
            }
            match () {
                _ if missing => outline(p, pic, 3.0, 1.5, ACCENT),
                _ if s.suite.media_chosen.contains(&asset.id) => outline(p, pic, 3.0, 1.5, studio::TEAL),
                _ if resp.hovered() => outline(p, pic, 3.0, 1.0, studio::TICK),
                _ => {}
            }
            let y = pic.bottom() + 11.0;
            let length = if asset.kind == MediaKind::Photo { String::new() } else { media::clock(asset.duration) };
            let length_r = p.text(pos2(pic.right(), y), Align2::RIGHT_CENTER, length, mono(11.0), studio::DIM);
            p.text(pos2(pic.left(), y - 1.0), Align2::LEFT_CENTER, elide(ui, &asset.name, f(12.0), (length_r.left() - 6.0 - pic.left()).max(0.0)), f(12.0), if missing { ACCENT } else { studio::TEXT });
            hits.read(&resp.on_hover_text(FILE_HINT), s, asset, bins);
        }
    }
}

fn drop_zone(ui: &Ui, r: Rect, s: &State) -> bool {
    let resp = ui.interact(r, ui.scope_id().with("studio-media-drop"), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Import files"));
    let hovering = ui.input(|i| !i.raw.hovered_files.is_empty());
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(r, 3.0, studio::HOVER);
    }
    if hovering {
        outline(p, r, 3.0, 1.0, studio::TEAL);
    } else {
        studio::dashed_rect(p, r, Stroke::new(1.0, studio::EDGE));
    }
    let (cy, ink) = (r.center().y, if hovering || resp.hovered() { studio::TEXT } else { studio::FAINT });
    studio::glyph::import(p, pos2(r.left() + 17.0, cy), ink);
    match import_key(s) {
        Some(key) => {
            let text = p.text(pos2(r.left() + 30.0, cy - 1.0), Align2::LEFT_CENTER, "Drop files, or", f(12.0), ink);
            studio::kbd(p, pos2(text.right() + 5.0, cy), Align2::LEFT_CENTER, &key);
        }
        None => drop(p.text(pos2(r.left() + 30.0, cy - 1.0), Align2::LEFT_CENTER, "Drop files, or click to import", f(12.0), ink)),
    }
    resp.on_hover_text("Import videos, photos or sound from this PC; dropping files anywhere in the window does too").clicked()
}

/// The bar along the bottom: the recent messages, the last one, and how many clips are chosen.
pub(super) fn status_bar(ui: &Ui, r: Rect, s: &mut State) {
    let menu = glyph_button(ui, pos2(r.left() + 12.0, r.center().y), "studio-recent", ico::LIST, 11.0, "Recent messages");
    let mut recent: Vec<&str> = s.said.iter().rev().map(|(text, _, _)| text.as_str()).collect();
    if recent.is_empty() {
        recent.push("No messages yet");
    }
    studio::popup(ui, &menu, menu.rect, &recent, usize::MAX);

    let p = ui.painter();
    let chosen = match s.suite.project().selection.len() {
        0 => "No clip selected".to_owned(),
        1 => "1 clip selected".to_owned(),
        n => format!("{n} clips selected"),
    };
    let right = p.text(pos2(r.right() - 9.0, r.center().y - 1.0), Align2::RIGHT_CENTER, chosen, f(12.0), studio::DIM);
    let rule_x = right.left() - 12.0;
    studio::vline(p, rule_x, Rangef::new(r.top() + 5.0, r.bottom() - 5.0), studio::RULE);

    let (text, ink) = match &s.toast {
        Some((text, since, bad)) => (text.as_str(), match () {
            _ if s.t - since > if *bad { 7.0 } else { 3.0 } => studio::FAINT,
            _ if *bad => ACCENT,
            _ => studio::DIM,
        }),
        None => ("", studio::FAINT),
    };
    p.text(pos2(r.left() + 33.0, r.center().y), Align2::CENTER_CENTER, ico::INFO, icon(11.0), ink);
    p.text(pos2(r.left() + 46.0, r.center().y - 1.0), Align2::LEFT_CENTER, elide(ui, text, f(12.0), (rule_x - r.left() - 58.0).max(0.0)), f(12.0), ink);
}

/// The band's cell under the left panel: what is in Media, and the chevron that folds it.
pub(super) fn left_status(ui: &Ui, r: Rect, s: &mut State) {
    let open = s.suite.media_panel_open || s.suite.mixer_open;
    if r.width() > 60.0 {
        let doc = &s.suite.project().doc;
        let files = doc.media.len();
        let total = doc.media.iter().filter(|m| m.kind != MediaKind::Photo).map(|m| m.duration).sum::<Ticks>();
        let used = match crate::shell::unused_media(doc) {
            unused if unused == files => "none used".to_owned(),
            0 => "all used".to_owned(),
            unused => format!("{unused} unused"),
        };
        let line = format!("{files} file{} · {} · {used}", if files == 1 { "" } else { "s" }, crate::shell::length(total));
        ui.painter().text(pos2(r.left() + 7.0, r.center().y), Align2::LEFT_CENTER, elide(ui, &line, mono(11.0), r.width() - 30.0), mono(11.0), studio::FAINT);
    }
    let (glyph, label) = if open { (ico::LEFT, "Hide the media panel") } else { (ico::RIGHT, "Show the media panel") };
    if glyph_button(ui, pos2(r.right() - 15.0, r.center().y), "studio-fold-left", glyph, 9.0, label).clicked() {
        s.suite.media_panel_open = !open;
        s.suite.mixer_open = false;
    }
}

/// The band's cell under the rail and the inspector: the chevron that folds the
/// inspector, and how many sections the chosen clip has and has changed, or how many
/// hold what the inspector is searched for.
pub(super) fn right_status(ui: &Ui, r: Rect, rail: Rect, s: &mut State) {
    let open = s.suite.inspector_panel_open || s.suite.scopes_open;
    let (glyph, label) = if open { (ico::RIGHT, "Hide the inspector") } else { (ico::LEFT, "Show the inspector") };
    if glyph_button(ui, pos2(rail.center().x, r.center().y), "studio-fold-right", glyph, 9.0, label).clicked() {
        s.suite.inspector_panel_open = !open;
        s.suite.scopes_open = false;
    }
    let Some(sel) = s.suite.project().selected().filter(|_| r.width() > 80.0) else { return };
    let doc = &s.suite.project().doc;
    let listed = inspector::sections(doc, sel);
    let n = listed.len();
    let query = &s.suite.inspector_find;
    let line = if query.trim().is_empty() {
        let changed = listed.iter().filter(|x| x.changed(doc, sel)).count();
        format!("{n} section{} · {changed} changed", if n == 1 { "" } else { "s" })
    } else {
        format!("{} of {n} sections", listed.iter().filter(|x| inspector::section_matches(**x, query)).count())
    };
    ui.painter().text(pos2(r.right() - 10.0, r.center().y), Align2::RIGHT_CENTER, elide(ui, &line, mono(11.0), r.width() - rail.width() - 14.0), mono(11.0), studio::FAINT);
}

/// The viewer: the program picture in a dark well, or the Source monitor's file while
/// one is open.
/// The Source and Program switch goes in the corner when the transport under it has no
/// room for it.
pub(super) fn studio_viewer(ui: &mut Ui, r: Rect, transport: Rect, s: &mut State) {
    ui.painter().rect_filled(r, 0.0, studio::VIEWER);
    let well = r.shrink(7.5);
    match s.suite.source {
        Some(view) => source_viewer(ui, well, s, view),
        None => {
            zoom_and_pan(ui, well, s);
            if let Some(shown) = viewer_picture(ui, well, s) {
                let px = shown.size() * ui.pixels_per_point();
                s.suite.viewer_px = (px.x.round() as u32, px.y.round() as u32);
                if s.suite.guides_on {
                    guides(&ui.painter().with_clip_rect(ui.clip_rect().intersect(well)), shown, s.suite.guides);
                }
                transform_box(ui, r, shown, s);
            }
        }
    }
    if switch_shown(s) && switch_room(ui, transport).is_none() {
        let w = switch_w(ui);
        source_switch(ui, Rect::from_min_size(pos2(well.right() - 8.0 - w, well.top() + 8.0), vec2(w, 24.0)), s);
    }
}

const ZOOM_NAMES: [&str; 6] = ["Auto", "25%", "50%", "100%", "200%", "400%"];
const ZOOM_LEAST: f32 = 0.1;

/// How big the program picture is at 100 %, in points: the canvas's pixels, once a
/// picture has been drawn.
pub(super) fn picture_points(ui: &Ui, s: &State) -> Option<Vec2> {
    s.suite.preview.as_ref()?;
    Some(canvas_points(s.suite.canvas_size(), ui.pixels_per_point()))
}

fn canvas_points((w, h): (u32, u32), ppp: f32) -> Vec2 {
    vec2(w.max(1) as f32, h.max(1) as f32) / ppp
}

fn zoomed(well: Rect, full: Vec2, zoom: Option<f32>, pan: Vec2) -> Rect {
    let size = full * zoom.unwrap_or_else(|| (well.width() / full.x).min(well.height() / full.y));
    let room = ((size - well.size()) / 2.0).max(Vec2::ZERO);
    Rect::from_center_size(well.center() + pan.clamp(-room, room), size)
}

fn zoom_about(well: Rect, full: Vec2, zoom: Option<f32>, pan: Vec2, at: Pos2, by: f32) -> (f32, Vec2) {
    let before = zoomed(well, full, zoom, pan);
    let zoom = (before.width() / full.x * by).clamp(ZOOM_LEAST, VIEWER_ZOOMS[VIEWER_ZOOMS.len() - 1]);
    let centre = at - (at - before.center()) / before.size() * (full * zoom);
    (zoom, zoomed(well, full, Some(zoom), centre - well.center()).center() - well.center())
}

/// The program picture drawn at `zoomed`'s place, cut to the well. Returns that place.
pub(super) fn picture_zoomed(ui: &Ui, well: Rect, texture: &TextureHandle, full: Vec2, zoom: Option<f32>, pan: Vec2) -> Rect {
    let shown = zoomed(well, full, zoom, pan);
    let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    ui.painter().with_clip_rect(ui.clip_rect().intersect(well)).add(epaint::RectShape::filled(shown, 0.0, Color32::WHITE).with_texture(texture.id(), whole));
    shown
}

fn zoom_and_pan(ui: &Ui, well: Rect, s: &mut State) {
    let Some(full) = picture_points(ui, s) else { return };
    let (at, by, delta, middle) = ui.input(|i| (i.pointer.hover_pos(), i.zoom_delta(), i.pointer.delta(), i.pointer.middle_down() && i.pointer.press_origin().is_some_and(|at| well.contains(at))));
    if let Some(at) = at.filter(|_| ui.rect_contains_pointer(well) && (by - 1.0).abs() > 1e-3) {
        let (zoom, pan) = zoom_about(well, full, s.suite.viewer_zoom, s.suite.viewer_pan, at, by);
        (s.suite.viewer_zoom, s.suite.viewer_pan) = (Some(zoom), pan);
    }
    if middle {
        s.suite.viewer_pan += delta;
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    }
    s.suite.viewer_pan = zoomed(well, full, s.suite.viewer_zoom, s.suite.viewer_pan).center() - well.center();
}

fn guides(p: &Painter, shown: Rect, which: [bool; 3]) {
    let ink = Color32::from_white_alpha(60);
    let [thirds, safe, centre] = which;
    if thirds {
        for t in [1.0 / 3.0, 2.0 / 3.0] {
            studio::vline(p, lerp(shown.x_range(), t), shown.y_range(), ink);
            studio::hline(p, shown.x_range(), lerp(shown.y_range(), t), ink);
        }
    }
    if safe {
        for share in [0.05, 0.1] {
            studio::dashed_rect(p, shown.shrink2(shown.size() * share), Stroke::new(1.0, ink));
        }
    }
    if centre {
        let c = shown.center();
        studio::hline(p, Rangef::new(c.x - 12.0, c.x + 12.0), c.y, ink);
        studio::vline(p, c.x, Rangef::new(c.y - 12.0, c.y + 12.0), ink);
    }
}

fn transform_box(ui: &Ui, viewer: Rect, shown: Rect, s: &mut State) {
    let proj = s.suite.project();
    let (Some(Selection::Video(vid)), playhead) = (proj.selected(), proj.playhead) else { return };
    let Some(clip) = proj.doc.video_clips().find(|c| c.id == vid && (c.timeline_start..c.timeline_start + c.duration).contains(&playhead)) else { return };
    let Some(size) = media_size(&proj.doc, clip) else { return };
    let (quad, centre) = layer_quad(shown, clip, size, playhead);
    let source = clip.source_at(playhead);
    let place = clip.transform_at(source);
    studio::frame_box(&ui.painter().with_clip_rect(viewer), viewer.shrink(7.5), quad);
    const CORNERS: [&str; 4] = ["Scale from top-left corner", "Scale from top-right corner", "Scale from bottom-right corner", "Scale from bottom-left corner"];
    for (corner, label) in quad.into_iter().zip(CORNERS) {
        let out = corner - centre;
        let cursor = if (out.x < 0.0) == (out.y < 0.0) { CursorIcon::ResizeNwSe } else { CursorIcon::ResizeNeSw };
        let id = ui.scope_id().with(("studio-scale", label));
        let held = ui.ctx().is_being_dragged(id) || ui.ctx().drag_stopped_id() == Some(id);
        if !held && !viewer.contains(corner) {
            continue;
        }
        let cell = Rect::from_center_size(corner, Vec2::splat(14.0));
        let handle = ui.interact(if held { cell } else { cell.intersect(viewer) }, id, Sense::drag());
        handle.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
        if handle.hovered() || handle.dragged() {
            ui.ctx().set_cursor_icon(cursor);
        }
        let grabbed = handle.id.with("grabbed");
        if handle.drag_started() {
            let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(corner);
            ui.data_mut(|d| d.insert_temp(grabbed, (place.scale, corner, origin)));
        }
        if handle.dragged()
            && let (Some(at), Some((from, grab, origin))) = (handle.interact_pointer_pos(), ui.data(|d| d.get_temp::<(f32, Pos2, Pos2)>(grabbed)))
        {
            let scale = corner_scale(from, grab, grab + (at - origin), centre, ui.input(|i| i.modifiers.shift));
            if scale != place.scale
                && let Some(clip) = s.suite.project_mut().doc.video_clip_mut(vid)
            {
                clip.set_transform_at(source, Transform { scale, ..place });
                s.suite.mark_scrub_dirty();
            }
        }
        if handle.drag_stopped()
            && let Some((from, _, _)) = ui.data_mut(|d| d.remove_temp::<(f32, Pos2, Pos2)>(grabbed))
            && (from != place.scale || !s.suite.preview_exact)
        {
            s.suite.mark_dirty();
        }
    }
}

fn switch_shown(s: &State) -> bool {
    s.suite.source.is_some() || s.suite.parked_source.is_some()
}

fn switch_w(ui: &Ui) -> f32 {
    2.0 * text_w(ui, "Source", f(12.5)).max(text_w(ui, "Program", f(12.5))) + 32.0
}

/// Where the transport `r` has room for the Source and Program switch: in its free band
/// left of the middle, or nearer the timecode in place of the length (then true).
fn switch_room(ui: &Ui, r: Rect) -> Option<(Rect, bool)> {
    let (w, cx, cy) = (switch_w(ui), r.center().x, r.center().y);
    let cell = |left: f32| Rect::from_x_y_ranges(left..=left + w, cy - 12.0..=cy + 12.0);
    let after_clock = r.left() + 15.0 + text_w(ui, "00:00:00:00", mono(12.5)) + 14.0;
    match () {
        _ if cx - 130.0 - (r.left() + 200.0) >= w => Some((cell(r.left() + 200.0), false)),
        _ if cx - 130.0 - after_clock >= w => Some((cell(after_clock), true)),
        _ => None,
    }
}

/// Switches the viewer between the Source monitor and the program, keeping the Source
/// monitor's file and marks aside while the program shows.
fn source_switch(ui: &Ui, cell: Rect, s: &mut State) {
    let showing = s.suite.source.is_some();
    match studio::segmented(ui, cell, "viewer-mode", &["Source", "Program"], if showing { 0 } else { 1 }) {
        Some(0) if !showing => {
            s.suite.source = s.suite.parked_source.take();
            s.suite.mark_dirty();
        }
        Some(1) if showing => {
            s.suite.parked_source = s.suite.source.take();
            s.suite.mark_dirty();
        }
        _ => {}
    }
}

/// The Source monitor: the file's picture with a chip naming it, and a strip under it to
/// scrub, its In to Out shaded.
fn source_viewer(ui: &Ui, well: Rect, s: &mut State, view: SourceView) {
    let Some(asset) = s.suite.project().doc.media.iter().find(|m| m.id == view.asset).cloned() else {
        s.suite.source = None;
        return;
    };
    let strip = Rect::from_x_y_ranges(well.x_range(), well.bottom() - 22.0..=well.bottom());
    let picture_r = Rect::from_min_max(well.min, pos2(well.right(), strip.top() - 6.0));
    let p = ui.painter();
    if asset.kind == MediaKind::Audio {
        p.text(picture_r.center(), Align2::CENTER_CENTER, format!("Sound: {}", asset.name), f(13.5), studio::DIM);
    } else if let Some(texture) = &s.suite.source_preview {
        picture(ui, picture_r, texture, 0.0);
    }

    let length = asset.duration.max(1);
    let x_of = |t: Ticks| strip.left() + strip.width() * (t as f32 / length as f32);
    p.rect_filled(strip, studio::R_CONTROL, studio::CHROME);
    if view.mark_in.is_some() || view.mark_out.is_some() {
        let span = Rangef::new(x_of(view.mark_in.unwrap_or(0)), x_of(view.mark_out.unwrap_or(length)));
        p.rect_filled(Rect::from_x_y_ranges(span, strip.y_range()), 0.0, Color32::from_rgba_unmultiplied(studio::TEAL.r(), studio::TEAL.g(), studio::TEAL.b(), 60));
    }
    outline(p, strip, studio::R_CONTROL, 1.0, studio::RULE);
    let x = x_of(view.at);
    p.rect_filled(Rect::from_x_y_ranges(x - 1.0..=x + 1.0, strip.y_range()), 0.0, studio::TEAL);
    let rate = s.suite.project().doc.rate;
    let scrub = ui.interact(strip, ui.scope_id().with("source-scrub"), Sense::click_and_drag());
    if let Some(pos) = scrub.interact_pointer_pos() {
        let at = rate.snap(((pos.x - strip.left()) / strip.width() * length as f32) as Ticks).clamp(0, (length - rate.frame()).max(0));
        if at != view.at {
            s.suite.source = Some(SourceView { at, ..view });
            if scrub.dragged() {
                s.suite.mark_scrub_dirty();
            } else {
                s.suite.mark_dirty();
            }
        }
    }
    if scrub.drag_stopped() {
        s.suite.mark_dirty();
    }

    let tag_w = text_w(ui, "SOURCE", sb(10.5)) + 6.0;
    let name = elide(ui, &asset.name, f(12.5), (well.width() * 0.5).max(40.0));
    let chip = Rect::from_min_size(well.min + vec2(8.0, 8.0), vec2(10.0 + tag_w + 18.0 + text_w(ui, &name, f(12.5)) + 30.0, 24.0));
    p.rect_filled(chip, studio::R_CONTROL, studio::CHROME);
    outline(p, chip, studio::R_CONTROL, 1.0, studio::RULE);
    let tag = studio::spaced(p, pos2(chip.left() + 10.0, chip.center().y), Align2::LEFT_CENTER, "SOURCE", sb(10.5), 1.0, studio::TEAL);
    p.text(pos2(tag.right() + 9.0, chip.center().y - 1.0), Align2::CENTER_CENTER, "·", f(12.5), studio::DIM);
    p.text(pos2(tag.right() + 18.0, chip.center().y - 1.0), Align2::LEFT_CENTER, name, f(12.5), studio::TEXT);
    if glyph_button(ui, pos2(chip.right() - 13.0, chip.center().y), "source-close", ico::CLOSE, 9.0, "Back to the timeline").on_hover_text("Back to the timeline (Esc)").clicked() {
        s.suite.source = None;
        s.suite.mark_dirty();
    }
}

/// The program meter in the column beside the viewer: the Source monitor's file where it
/// is shown while one is open, else the mix while it plays. A click opens the mixer.
pub(super) fn master_meter(ui: &Ui, r: Rect, s: &mut State) {
    let resp = ui.interact(r.shrink2(vec2(4.0, 0.0)), ui.scope_id().with("studio-meter"), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Open the mixer"));
    let levels = s.suite.source_level().unwrap_or_else(|| if s.suite.playing { s.suite.master_level() } else { [0.0; 2] });
    studio::meter_v(ui, r, levels, &mut s.suite.meter_hold, s.t);
    if resp.on_hover_text("Mixer: track levels, buses and the master").clicked() {
        s.suite.mixer_open = true;
    }
}

/// A 26 point cell of the transport that `paint` draws in the ink it is given, telling
/// assistive tools its `label`. It only shows what it would do while `live` is false.
fn transport_cell(ui: &Ui, centre: Pos2, salt: &str, label: &str, live: bool, paint: impl FnOnce(&Painter, Pos2, Color32)) -> Response {
    let r = Rect::from_center_size(centre, Vec2::splat(26.0));
    let resp = ui.interact(r, ui.scope_id().with(salt), if live { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, live, label));
    let hot = live && resp.hovered();
    if hot {
        ui.painter().rect_filled(r, studio::R_CONTROL, studio::HOVER);
    }
    let ink = match () {
        _ if !live => studio::OFF,
        _ if hot => studio::TEXT,
        _ => studio::DIM,
    };
    paint(ui.painter(), centre, ink);
    resp
}

/// The row under the viewer: where the playhead is, the transport in the middle, the
/// Source and Program switch and the Source monitor's edits beside it, and the viewer's
/// zoom, guides and full screen at the right.
pub(super) fn studio_transport(ui: &Ui, r: Rect, s: &mut State) {
    use studio::glyph;
    let rate = s.suite.project().doc.rate;
    let source = s.suite.source.and_then(|view| s.suite.project().doc.media.iter().find(|m| m.id == view.asset).map(|m| (view, m.duration)));
    let (at, length) = source.map_or((s.suite.project().playhead, s.suite.duration()), |(view, duration)| (view.at, duration));
    let (cx, cy) = (r.center().x, r.center().y);
    let p = ui.painter();

    let clock = p.text(pos2(r.left() + 15.0, cy), Align2::LEFT_CENTER, timecode(at, rate), mono(12.5), studio::TEXT_HI);
    ui.interact(clock, ui.scope_id().with("suite-timecode"), Sense::hover()).on_hover_text(format!("Length {} · {} fps", timecode(length, rate), trim_number(rate.fps() as f32)));
    let switch = switch_room(ui, r).filter(|_| switch_shown(s));
    let total = format!("/ {}", timecode(length, rate));
    let mut after_clock = clock.right() + 14.0;
    if !switch.is_some_and(|(_, instead_of_total)| instead_of_total) && after_clock + text_w(ui, &total, mono(12.5)) < cx - 125.0 {
        after_clock = p.text(pos2(after_clock, cy), Align2::LEFT_CENTER, total, mono(12.5), studio::DIM).right() + 10.0;
    }
    if s.suite.shuttle != 0 && s.suite.shuttle != 1 {
        let speed = p.layout_no_wrap(format!("{}×", s.suite.shuttle), mono(11.0), studio::TEXT);
        let chip = Rect::from_min_size(pos2(after_clock, cy - 9.0), vec2(speed.size().x + 10.0, 18.0));
        p.rect_filled(chip, studio::R_CONTROL, studio::CONTROL);
        p.galley(pos2(chip.left() + 5.0, cy - speed.size().y / 2.0), speed, studio::TEXT);
    }
    if let Some((cell, _)) = switch {
        source_switch(ui, cell, s);
    }

    let source_open = source.is_some();
    let (hint_in, hint_out) = if source_open { ("Mark where the part starts (I)", "Mark where the part ends (O)") } else { ("Mark where the part to play starts (I)", "Mark where the part to play ends (O)") };
    if transport_cell(ui, pos2(cx - 107.0, cy), "transport-in", "Mark In", true, |p, c, ink| glyph::mark(p, c, false, ink)).on_hover_text(hint_in).clicked() {
        mark(s, false);
    }
    if transport_cell(ui, pos2(cx - 78.0, cy), "transport-start", "Go to start", true, |p, c, ink| glyph::end(p, c, -1.0, ink)).on_hover_text("Go to the start (Home)").clicked() {
        go_to(s, false);
    }
    if transport_cell(ui, pos2(cx - 50.0, cy), "transport-back", "Step back", true, |p, c, ink| glyph::step(p, c, -1.0, ink)).on_hover_text("One frame back (Left)").clicked() {
        s.suite.step(-1);
    }
    let playing = s.suite.playing;
    if transport_cell(ui, pos2(cx - 18.0, cy), "transport-play", if playing { "Pause" } else { "Play" }, true, |p, c, _| if playing { glyph::pause(p, c, studio::TEXT_HI) } else { glyph::play(p, c, studio::TEXT_HI) }).on_hover_text("Play / Pause (Space)").clicked() {
        toggle_playback(s);
    }
    if transport_cell(ui, pos2(cx + 13.0, cy), "transport-on", "Step forward", true, |p, c, ink| glyph::step(p, c, 1.0, ink)).on_hover_text("One frame on (Right)").clicked() {
        s.suite.step(1);
    }
    if transport_cell(ui, pos2(cx + 40.0, cy), "transport-end", "Go to end", true, |p, c, ink| glyph::end(p, c, 1.0, ink)).on_hover_text("Go to the end (End)").clicked() {
        go_to(s, true);
    }
    if transport_cell(ui, pos2(cx + 69.0, cy), "transport-out", "Mark Out", true, |p, c, ink| glyph::mark(p, c, true, ink)).on_hover_text(hint_out).clicked() {
        mark(s, true);
    }
    studio::vline(ui.painter(), cx + 86.0, Rangef::new(cy - 9.0, cy + 9.0), studio::EDGE);
    let looping = s.suite.looping;
    let loop_hint = if looping { "Stop looping (Ctrl+L)" } else { "Play the part between In and Out, or the whole timeline, over and over (Ctrl+L)" };
    if transport_cell(ui, pos2(cx + 105.0, cy), "transport-loop", "Loop", true, |p, c, ink| {
        p.text(c, Align2::CENTER_CENTER, ico::LOOP, icon(13.0), if looping { studio::TEAL } else { ink });
    }).on_hover_text(loop_hint).clicked() {
        s.suite.looping ^= true;
    }

    let mut edits_band = Rangef::new(cx + 125.0, r.right() - 130.0);
    let edits = [("source-insert", "Insert", "Put it at the playhead, moving what follows later (,)"), ("source-over", "Overwrite", "Put it at the playhead over what is there (.)"), ("source-append", "Append", "Put it after the last clip of the target track")];
    let widths = edits.map(|(_, label, _)| studio::button_w(ui, "", label, false));
    let crowded = source_open && widths.iter().sum::<f32>() + 8.0 > edits_band.span();
    if crowded {
        edits_band.max = r.right() - 10.0;
    }
    if source_open {
        let mut x = edits_band.min;
        let mut picked = [false; 3];
        for ((salt, label, hint), (w, hit)) in edits.into_iter().zip(widths.into_iter().zip(&mut picked)) {
            if x + w > edits_band.max {
                break;
            }
            let cell = Rect::from_x_y_ranges(x..=x + w, cy - 12.0..=cy + 12.0);
            *hit = studio::button(ui, cell, salt, "", label, false, Kind::Ghost).on_hover_text(hint).clicked();
            x += w + 4.0;
        }
        let [insert, over, append] = picked;
        if (insert || over || append) && !s.suite.edit_from_source(insert, append) {
            s.say("Mark an In before the Out", true);
        }
    }
    if !crowded {
        viewer_controls(ui, r, s);
    }
}

fn viewer_controls(ui: &Ui, r: Rect, s: &mut State) {
    use studio::glyph;
    let cy = r.center().y;
    let program = s.suite.source.is_none();
    let zoom_cell = Rect::from_x_y_ranges(r.right() - 126.0..=r.right() - 78.0, cy - 13.0..=cy + 13.0);
    let zoom = ui.interact(zoom_cell, ui.scope_id().with("viewer-zoom"), if program { Sense::click() } else { Sense::hover() });
    zoom.widget_info(|| WidgetInfo::labeled(Role::Button, program, "Viewer zoom"));
    let ink = match () {
        _ if !program => studio::OFF,
        _ if zoom.hovered() => studio::TEXT,
        _ => studio::DIM,
    };
    if program && zoom.hovered() {
        ui.painter().rect_filled(zoom_cell, studio::R_CONTROL, studio::HOVER);
    }
    let shown = s.suite.viewer_zoom.map_or_else(|| ZOOM_NAMES[0].to_owned(), |z| format!("{:.0}%", z * 100.0));
    let text = ui.painter().text(pos2(r.right() - 122.0, cy - 1.0), Align2::LEFT_CENTER, shown, f(12.0), ink);
    ui.painter().text(pos2((r.right() - 89.0).max(text.right() + 7.0), cy), Align2::CENTER_CENTER, ico::UP, icon(8.0), ink);
    let zoom = zoom.on_hover_text("Viewer zoom: Ctrl+wheel zooms about the pointer, the middle button pans, a double-click fits the picture");
    let sel = s.suite.viewer_zoom.map_or(0, |z| VIEWER_ZOOMS.iter().position(|v| (v - z).abs() < 1e-3).map_or(usize::MAX, |i| i + 1));
    if let Some(i) = kit::popup_at(ui, &zoom, zoom_cell, &ZOOM_NAMES, sel, true) {
        (s.suite.viewer_zoom, s.suite.viewer_pan) = (i.checked_sub(1).map(|i| VIEWER_ZOOMS[i]), Vec2::ZERO);
    }
    if zoom.double_clicked() {
        (s.suite.viewer_zoom, s.suite.viewer_pan) = (None, Vec2::ZERO);
    }

    let on = s.suite.guides_on;
    let hint = if on { "Hide the guides" } else { "Show the guides: thirds, safe areas, centre" };
    if transport_cell(ui, pos2(r.right() - 62.0, cy), "viewer-guides", "Guides", program, |p, c, ink| glyph::lattice(p, c, if on && program { studio::TEAL } else { ink })).on_hover_text(hint).clicked() {
        s.suite.guides_on ^= true;
    }
    let chevron_cell = Rect::from_center_size(pos2(r.right() - 43.0, cy), vec2(12.0, 26.0));
    let chevron = ui.interact(chevron_cell, ui.scope_id().with("viewer-guide-options"), if program { Sense::click() } else { Sense::hover() });
    chevron.widget_info(|| WidgetInfo::labeled(Role::Button, program, "Guide options"));
    let ink = match () {
        _ if !program => studio::OFF,
        _ if chevron.hovered() => studio::TEXT,
        _ => studio::DIM,
    };
    if program && chevron.hovered() {
        ui.painter().rect_filled(chevron_cell, studio::R_CONTROL, studio::HOVER);
    }
    ui.painter().text(pos2(r.right() - 44.0, cy), Align2::CENTER_CENTER, ico::UP, icon(8.0), ink);
    let mut pick = None;
    if program {
        Popup::menu(&chevron).align(RectAlign::TOP_START).show(|ui| {
            for (shown, name) in s.suite.guides.iter_mut().zip(["Thirds", "Safe areas", "Centre"]) {
                if ui.checkbox(shown, name).changed() && *shown {
                    s.suite.guides_on = true;
                }
            }
            ui.separator();
            canvas_menus(ui, s.suite.project().doc.canvas, &mut pick);
        });
    }
    if let Some(pick) = pick {
        apply_viewer_pick(s, pick);
    }

    let full = s.suite.viewer_full;
    let (label, hint) = if full { ("Leave full screen", "Leave full screen (Esc)") } else { ("Full screen", "Full screen (F)") };
    if transport_cell(ui, pos2(r.right() - 21.0, cy), "viewer-full", label, true, |p, c, ink| if full { p.text(c, Align2::CENTER_CENTER, ico::WINDOWED, icon(13.0), ink); } else { glyph::corners(p, c, ink) }).on_hover_text(hint).clicked() {
        s.suite.viewer_full ^= true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_viewer_fits_the_picture_or_zooms_it_about_a_point_never_panned_past_its_edges() {
        let (well, full) = (Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 500.0)), vec2(1920.0, 1080.0));
        let fitted = zoomed(well, full, None, vec2(300.0, 0.0));
        assert_eq!((fitted.center(), fitted.height()), (well.center(), 500.0));
        assert_eq!(zoomed(well, full, Some(0.25), vec2(300.0, 0.0)), Rect::from_center_size(well.center(), vec2(480.0, 270.0)));
        let actual = zoomed(well, full, Some(1.0), vec2(2000.0, -100.0));
        assert_eq!((actual.size(), actual.center()), (full, pos2(500.0 + 460.0, 250.0 - 100.0)));
        let at = pos2(800.0, 100.0);
        let (zoom, pan) = zoom_about(well, full, None, Vec2::ZERO, at, 2.0);
        assert!((zoom - 2.0 * 500.0 / 1080.0).abs() < 1e-5);
        let before = zoomed(well, full, None, Vec2::ZERO);
        let after = zoomed(well, full, Some(zoom), pan);
        assert!((((at - before.min) / before.size()) - ((at - after.min) / after.size())).length() < 1e-4, "the point under the pointer stays");
        assert_eq!(zoom_about(well, full, Some(4.0), Vec2::ZERO, at, 3.0).0, 4.0);
        assert_eq!(zoom_about(well, full, Some(0.1), Vec2::ZERO, at, 0.5).0, ZOOM_LEAST);
        assert_eq!(picture_long_side((1500, 844), (1920, 1080)), 1500);
        assert_eq!(picture_long_side((400, 225), (1920, 1080)), 800);
        assert_eq!(picture_long_side((7680, 4320), (1920, 1080)), 1920);
        assert_eq!(picture_long_side((1500, 844), (640, 360)), 800);
    }

    #[test]
    fn the_exact_render_size_comes_from_the_canvas_and_the_well_alone() {
        let long_side = |well: Vec2, canvas: (u32, u32), ppp: f32| {
            let px = zoomed(Rect::from_min_size(Pos2::ZERO, well), canvas_points(canvas, ppp), None, Vec2::ZERO).size() * ppp;
            picture_long_side((px.x.round() as u32, px.y.round() as u32), canvas)
        };
        assert_eq!(long_side(vec2(908.0, 454.0), (1920, 1080), 1.0), 807);
        assert_eq!(long_side(vec2(916.0, 458.0), (1920, 1080), 1.0), 814);
        assert_eq!(long_side(vec2(908.0, 454.0), (1920, 1080), 1.25), 1009);
        assert_eq!(long_side(vec2(600.0, 1000.0), (1080, 1920), 1.0), 1000);
    }
}
