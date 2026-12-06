//! The Media page: every file of the project as a picture, sorted into bins, filtered
//! by kind or by use, and sent to a page from a bar along the bottom.
use crate::{
    doc::{MediaAsset, MediaKind, secs},
    kit::*,
    state::{Action, Page, State},
    suite::stop_playing,
    suite_state::{MediaFilter, MediaSort, SourceView},
};
use eframe::egui::*;
use std::collections::BTreeMap;

const KIND_VIDEO: Color32 = Color32::from_rgb(92, 182, 255);
const KIND_PHOTO: Color32 = Color32::from_rgb(242, 193, 78);
const KIND_SOUND: Color32 = Color32::from_rgb(79, 209, 161);

pub fn kind_colour(kind: MediaKind) -> Color32 {
    match kind {
        MediaKind::Video => KIND_VIDEO,
        MediaKind::Photo => KIND_PHOTO,
        MediaKind::Audio => KIND_SOUND,
    }
}

fn group_of(asset: &MediaAsset) -> String {
    asset.bin.clone().unwrap_or_else(|| match asset.kind {
        MediaKind::Video => "Videos".to_owned(),
        MediaKind::Photo => "Photos".to_owned(),
        MediaKind::Audio => "Sound".to_owned(),
    })
}

pub(crate) fn clock(ticks: i64) -> String {
    let all = secs(ticks).round().max(0.0) as u32;
    format!("{}:{:02}", all / 60, all % 60)
}

fn bytes(n: u64) -> String {
    match n {
        n if n >= 1_000_000_000 => format!("{:.1} GB", n as f64 / 1e9),
        n if n >= 1_000_000 => format!("{:.0} MB", n as f64 / 1e6),
        n => format!("{:.0} KB", (n as f64 / 1e3).max(1.0)),
    }
}

/// Where a file is used on the open sequence: its tracks, "V1 and A1".
fn places(s: &State, asset: &MediaAsset) -> Vec<String> {
    let doc = &s.suite.project().doc;
    let mut found: Vec<String> = doc.video.iter().enumerate().filter(|(_, t)| t.clips.iter().any(|c| c.asset_id == asset.id)).map(|(i, _)| format!("V{}", i + 1)).collect();
    found.extend(doc.audio.iter().enumerate().filter(|(_, t)| t.clips.iter().any(|c| c.path == asset.path)).map(|(i, _)| format!("A{}", i + 1)));
    found
}

fn joined(list: &[String]) -> String {
    match list {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn keeps(s: &State, asset: &MediaAsset) -> bool {
    let missing = s.suite.missing.contains(&asset.path);
    let wanted = match s.suite.media_filter {
        MediaFilter::All => true,
        MediaFilter::Kind(kind) => asset.kind == kind,
        MediaFilter::Unused => places(s, asset).is_empty(),
        MediaFilter::Missing => missing,
    };
    let needle = s.suite.media_search.trim().to_lowercase();
    wanted && (needle.is_empty() || asset.name.to_lowercase().contains(&needle) || group_of(asset).to_lowercase().contains(&needle))
}

/// The files the filter and the search keep, in the chosen order.
pub(crate) fn shown(s: &State) -> Vec<MediaAsset> {
    let mut shown: Vec<MediaAsset> = s.suite.project().doc.media.iter().filter(|m| keeps(s, m)).cloned().collect();
    match s.suite.media_sort {
        MediaSort::Bin | MediaSort::Name => shown.sort_by_key(|m| m.name.to_lowercase()),
        MediaSort::Length => shown.sort_by_key(|m| std::cmp::Reverse(m.duration)),
        MediaSort::Kind => shown.sort_by_key(|m| (m.kind as u8, m.name.to_lowercase())),
    }
    shown
}

fn disk_size(s: &mut State, asset: &MediaAsset) -> Option<u64> {
    *s.suite.disk_sizes.entry(asset.path.clone()).or_insert_with(|| std::fs::metadata(&asset.path).ok().map(|m| m.len()))
}

/// Sends the chosen files to `page`: a file already on the sequence has its clips
/// chosen there, any other goes after the last clip of its track.
fn send(s: &mut State, ids: &[u64], page: Page) {
    stop_playing(s);
    let chosen = s.suite.send_media(ids);
    s.page = page;
    s.suite.mark_dirty();
    let what = if ids.len() == 1 { "1 file".to_owned() } else { format!("{} files", ids.len()) };
    s.say(format!("{what} in {}, {chosen} clip{} chosen", page.name(), if chosen == 1 { "" } else { "s" }), false);
}

pub(crate) fn open_in_source(s: &mut State, id: u64) {
    stop_playing(s);
    s.suite.source = Some(SourceView { asset: id, at: 0, mark_in: None, mark_out: None });
    s.page = Page::Studio;
    s.suite.mark_dirty();
}

/// Media: the filters and tools along the top, the files as pictures under their bins,
/// and, while files are chosen, the bar that sends them to a page.
pub fn media_page(ui: &mut Ui, r: Rect, s: &mut State) {
    card(ui, r, PANEL);
    let inner = r.shrink2(vec2(16.0, 14.0));
    let known: Vec<u64> = s.suite.project().doc.media.iter().map(|m| m.id).collect();
    s.suite.media_chosen.retain(|id| known.contains(id));
    let has_choice = !s.suite.media_chosen.is_empty();
    let bar_h = if has_choice { 68.0 } else { 0.0 };
    let tools = Rect::from_min_size(inner.min, vec2(inner.width(), 36.0));
    toolbar(ui, tools, s);
    let grid = Rect::from_min_max(pos2(inner.left(), tools.bottom() + 14.0), pos2(inner.right(), inner.bottom() - if has_choice { bar_h + 12.0 } else { 0.0 }));
    files(ui, grid, s);
    if has_choice {
        let bar = Rect::from_min_max(pos2(r.left() + 8.0, r.bottom() - bar_h - 8.0), r.max - vec2(8.0, 8.0));
        choice_bar(ui, bar, s);
    }
}

fn chip(ui: &Ui, r: Rect, salt: &str, label: &str, count: Option<usize>, on: bool, dot: Option<Color32>) -> bool {
    let resp = ui.interact(r, ui.scope_id().with(("media-chip", salt)), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    let p = ui.painter();
    p.rect_filled(r, r.height() / 2.0, if on || resp.hovered() { RAISED } else { INSET });
    if on {
        outline(p, r, r.height() / 2.0, 1.5, LIT);
    }
    let mut x = r.left() + 14.0;
    if let Some(colour) = dot {
        p.circle_filled(pos2(x + 3.0, r.center().y), 3.5, colour);
        x += 14.0;
    }
    p.text(pos2(x, r.center().y - 1.0), Align2::LEFT_CENTER, label, sb(13.0), if on { TEXT } else { DIM });
    if let Some(n) = count {
        let w = text_w(ui, label, sb(13.0));
        p.text(pos2(x + w + 8.0, r.center().y - 1.0), Align2::LEFT_CENTER, n.to_string(), f(12.5), FAINT);
    }
    resp.clicked()
}

fn chip_w(ui: &Ui, label: &str, count: Option<usize>, dot: bool) -> f32 {
    28.0 + text_w(ui, label, sb(13.0)) + count.map_or(0.0, |n| 8.0 + text_w(ui, &n.to_string(), f(12.5))) + if dot { 14.0 } else { 0.0 }
}

fn toolbar(ui: &mut Ui, r: Rect, s: &mut State) {
    let media: Vec<MediaAsset> = s.suite.project().doc.media.clone();
    let count = |kind: MediaKind| media.iter().filter(|m| m.kind == kind).count();
    let unused = media.iter().filter(|m| places(s, m).is_empty()).count();
    let missing = media.iter().filter(|m| s.suite.missing.contains(&m.path)).count();
    let filters = [
        ("All", Some(media.len()), MediaFilter::All, None),
        ("Video", Some(count(MediaKind::Video)), MediaFilter::Kind(MediaKind::Video), None),
        ("Photos", Some(count(MediaKind::Photo)), MediaFilter::Kind(MediaKind::Photo), None),
        ("Sound", Some(count(MediaKind::Audio)), MediaFilter::Kind(MediaKind::Audio), None),
        ("Not used yet", Some(unused), MediaFilter::Unused, None),
        ("Missing", Some(missing), MediaFilter::Missing, Some(Color32::from_rgb(255, 89, 100))),
    ];
    let mut row = Row(r);
    for (label, n, filter, dot) in filters {
        if filter == MediaFilter::Missing && missing == 0 {
            continue;
        }
        let w = chip_w(ui, label, n, dot.is_some());
        let cell = row.left(w).shrink2(vec2(0.0, 2.0));
        if chip(ui, cell, label, label, n, s.suite.media_filter == filter, dot) {
            s.suite.media_filter = filter;
        }
        row.left(6.0);
    }
    let import_w = button_w(ui, ico::PLUS, "Import", false);
    if button(ui, row.right(import_w), "media-import", ico::PLUS, "Import", false, Kind::Plain).on_hover_text("Add videos, photos or sound from this PC; dropping files anywhere does too").clicked() {
        s.actions.push(Action::ImportMedia);
    }
    row.right(8.0);
    let sorts = [MediaSort::Bin, MediaSort::Name, MediaSort::Length, MediaSort::Kind];
    let names: Vec<String> = sorts.iter().map(|m| format!("Sort: {}", m.name())).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let at = sorts.iter().position(|m| *m == s.suite.media_sort).unwrap_or(0);
    if let Some(pick) = dropdown(ui, row.right(140.0), "media-sort", &names, at) {
        s.suite.media_sort = sorts[pick];
    }
    row.right(8.0);
    let search = row.right(220.0);
    ui.painter().rect_filled(search, R, SUNK);
    let mut field = ui.new_child(UiBuilder::new().max_rect(search.shrink2(vec2(12.0, 6.0))).layout(Layout::left_to_right(Align::Center)));
    field.add(TextEdit::singleline(&mut s.suite.media_search).frame(Frame::NONE).hint_text(RichText::new("Search names and bins").color(FAINT)).desired_width(search.width() - 24.0).font(f(13.0)).text_color(TEXT));
}

fn files(ui: &mut Ui, r: Rect, s: &mut State) {
    let media_empty = s.suite.project().doc.media.is_empty();
    let kept = shown(s);
    let shown: Vec<&MediaAsset> = kept.iter().collect();
    let mut groups: BTreeMap<String, Vec<&MediaAsset>> = BTreeMap::new();
    if s.suite.media_sort == MediaSort::Bin {
        for m in &shown {
            groups.entry(group_of(m)).or_default().push(m);
        }
    } else {
        groups.insert(String::new(), shown.clone());
    }
    if media_empty {
        let text = "No media yet. Import files, or drop them anywhere in the window, and they will be sorted here.";
        ui.painter().text(r.center(), Align2::CENTER_CENTER, text, f(14.0), FAINT);
        return;
    }
    if shown.is_empty() {
        ui.painter().text(r.center_top() + vec2(0.0, 40.0), Align2::CENTER_CENTER, "No file matches this filter", f(14.0), FAINT);
        return;
    }
    let cols = ((r.width() + 16.0) / 276.0).floor().max(2.0) as usize;
    let gap = 16.0;
    let tile_w = (r.width() - 10.0 - gap * (cols as f32 - 1.0)) / cols as f32;
    let tile_h = tile_w * 9.0 / 16.0 + 78.0;
    let adding = ui.input(|i| i.modifiers.ctrl || i.modifiers.shift);
    let mut clicked: Option<u64> = None;
    let mut opened: Option<u64> = None;
    let mut menu: Option<(u64, MenuPick)> = None;
    let bins: Vec<String> = s.suite.project().doc.media.iter().filter_map(|m| m.bin.clone()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let mut child = ui.new_child(UiBuilder::new().max_rect(r));
    let faded = ScrollArea::vertical().id_salt("media-grid").auto_shrink(false).show(&mut child, |ui| {
        ui.set_width(r.width() - 10.0);
        let cells: Vec<(&String, usize, &MediaAsset)> = groups.iter().flat_map(|(group, items)| items.iter().enumerate().map(move |(i, m)| (group, i, *m))).collect();
        for line in cells.chunks(cols) {
            let head_h = if line.iter().any(|(group, _, _)| !group.is_empty()) { 30.0 } else { 0.0 };
            let (band, _) = ui.allocate_exact_size(vec2(ui.available_width(), head_h + tile_h), Sense::hover());
            for (i, (group, nth, asset)) in line.iter().enumerate() {
                let x = band.left() + i as f32 * (tile_w + gap);
                let starts = *nth == 0 || i == 0;
                if !group.is_empty() && starts {
                    let items = &groups[*group];
                    let span = line[i..].iter().take_while(|(g, _, _)| g == group).count() as f32;
                    let room = span * (tile_w + gap) - gap;
                    let title = if *nth == 0 { group.to_string() } else { format!("{group}, continued") };
                    let total: i64 = items.iter().filter(|m| m.kind != MediaKind::Photo).map(|m| m.duration).sum();
                    let note = format!("{} file{}{}", items.len(), if items.len() == 1 { "" } else { "s" }, if total > 0 { format!(", {}", clock(total)) } else { String::new() });
                    let at = pos2(x + 2.0, band.top() + 13.0);
                    let title = elide(ui, &title, sb(14.0), room);
                    let name_w = text_w(ui, &title, sb(14.0));
                    ui.painter().text(at, Align2::LEFT_CENTER, &title, sb(14.0), TEXT);
                    if name_w + 10.0 + text_w(ui, &note, f(12.5)) < room {
                        ui.painter().text(at + vec2(name_w + 10.0, 0.0), Align2::LEFT_CENTER, note, f(12.5), FAINT);
                    }
                }
                let cell = Rect::from_min_size(pos2(x, band.top() + head_h), vec2(tile_w, tile_h));
                let resp = media_tile(ui, cell, s, asset);
                if resp.double_clicked() {
                    opened = Some(asset.id);
                } else if resp.clicked() {
                    clicked = Some(asset.id);
                }
                resp.context_menu(|ui| {
                    if let Some(pick) = tile_menu(ui, s, asset, &bins) {
                        menu = Some((asset.id, pick));
                        ui.close();
                    }
                });
            }
            ui.add_space(14.0);
        }
    });
    fade_scroll(child.painter(), &faded, PANEL);
    if let Some(id) = opened {
        open_in_source(s, id);
    } else if let Some(id) = clicked {
        choose(s, id, adding);
    }
    if let Some((id, pick)) = menu {
        apply_pick(s, id, pick);
    }
}

/// A click on file `id`: it alone is chosen, or no file when it was the only one; with
/// `adding` (Ctrl or Shift held) it joins or leaves the files chosen.
pub(crate) fn choose(s: &mut State, id: u64, adding: bool) {
    let chosen = &mut s.suite.media_chosen;
    if adding {
        match chosen.iter().position(|c| *c == id) {
            Some(at) => {
                chosen.remove(at);
            }
            None => chosen.push(id),
        }
    } else if chosen.as_slice() == [id] {
        chosen.clear();
    } else {
        *chosen = vec![id];
    }
}

/// Does what was picked in file `id`'s right-click menu, to all the chosen files when
/// it is one of them.
pub(crate) fn apply_pick(s: &mut State, id: u64, pick: MenuPick) {
    let ids = if s.suite.media_chosen.contains(&id) { s.suite.media_chosen.clone() } else { vec![id] };
    match pick {
        MenuPick::Source => open_in_source(s, id),
        MenuPick::Send(page) => send(s, &ids, page),
        MenuPick::Bin(name) => {
            for m in s.suite.project_mut().doc.media.iter_mut().filter(|m| ids.contains(&m.id)) {
                m.bin = name.clone();
            }
            s.suite.mark_dirty();
        }
        MenuPick::Relink => s.actions.push(Action::Relink(id)),
        MenuPick::Folder => {
            if let Some(folder) = s.suite.project().doc.media.iter().find(|m| m.id == id).and_then(|m| m.path.parent()) {
                s.actions.push(Action::Open(folder.to_path_buf()));
            }
        }
        MenuPick::Remove => {
            let used: Vec<u64> = ids.iter().copied().filter(|i| s.suite.project().doc.media.iter().find(|m| m.id == *i).is_some_and(|m| !places(s, m).is_empty())).collect();
            if used.is_empty() {
                for i in &ids {
                    s.suite.remove_media(*i);
                }
                s.suite.media_chosen.retain(|c| !ids.contains(c));
            } else {
                s.say("A file on the timeline stays in the project; take its clips off first", true);
            }
        }
    }
}

pub(crate) enum MenuPick {
    Source,
    Send(Page),
    Bin(Option<String>),
    Relink,
    Folder,
    Remove,
}

pub(crate) fn tile_menu(ui: &mut Ui, s: &State, asset: &MediaAsset, bins: &[String]) -> Option<MenuPick> {
    let mut pick = None;
    if asset.kind != MediaKind::Photo && ui.button("Open in the Source monitor").clicked() {
        pick = Some(MenuPick::Source);
    }
    for page in [Page::Studio, Page::Spectrum, Page::Fx, Page::Focus] {
        if ui.button(format!("Send to {}", page.name())).clicked() {
            pick = Some(MenuPick::Send(page));
        }
    }
    ui.separator();
    ui.menu_button("Move to a bin", |ui| {
        for bin in bins {
            if ui.button(bin).clicked() {
                pick = Some(MenuPick::Bin(Some(bin.clone())));
            }
        }
        let fresh = (1..).map(|n| if n == 1 { "New bin".to_owned() } else { format!("New bin {n}") }).find(|n| !bins.contains(n)).unwrap_or_default();
        if ui.button(format!("{fresh} (a new one)")).clicked() {
            pick = Some(MenuPick::Bin(Some(fresh)));
        }
        if asset.bin.is_some() && ui.button("Out of its bin").clicked() {
            pick = Some(MenuPick::Bin(None));
        }
    });
    if s.suite.missing.contains(&asset.path) && ui.button("Relink…").clicked() {
        pick = Some(MenuPick::Relink);
    }
    if ui.button("Show its folder").clicked() {
        pick = Some(MenuPick::Folder);
    }
    ui.separator();
    if ui.button("Remove from the project").clicked() {
        pick = Some(MenuPick::Remove);
    }
    pick
}

fn media_tile(ui: &mut Ui, r: Rect, s: &mut State, asset: &MediaAsset) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(("media-tile", asset.id)), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, &asset.name));
    let chosen = s.suite.media_chosen.contains(&asset.id);
    let missing = s.suite.missing.contains(&asset.path);
    let pic = Rect::from_min_size(r.min, vec2(r.width(), r.width() * 9.0 / 16.0));
    let p = ui.painter();
    p.rect_filled(pic, R, SUNK);
    match (asset.kind, s.suite.thumbs.get(&asset.path)) {
        (MediaKind::Audio, _) => {
            let peaks = s.suite.waveforms.get(&(asset.path.clone(), 0)).cloned();
            let mid = pic.center().y;
            let steps = (pic.width() / 4.0) as usize;
            for i in 0..steps {
                let loud = match &peaks {
                    Some(peaks) if !peaks.is_empty() => peaks[(i * peaks.len() / steps.max(1)).min(peaks.len() - 1)].min(1.0),
                    _ => 0.08,
                };
                let x = pic.left() + 2.0 + i as f32 * 4.0;
                let h = (loud * pic.height() * 0.42).max(1.0);
                p.line_segment([pos2(x, mid - h), pos2(x, mid + h)], Stroke::new(2.0, KIND_SOUND));
            }
        }
        (_, Some(texture)) => cover(&p, pic, &texture, R),
        (kind, None) => drop(p.text(pic.center(), Align2::CENTER_CENTER, if kind == MediaKind::Photo { ico::CAMERA } else { ico::VIDEO }, icon(22.0), FAINT)),
    }
    if chosen {
        outline(p, pic.expand(2.0), R + 2.0, 2.0, LIT);
        let tick = pic.left_top() + vec2(18.0, 18.0);
        p.circle_filled(tick, 10.0, LIT);
        p.text(tick, Align2::CENTER_CENTER, ico::CHECK, icon(10.0), INK);
    } else if missing {
        outline(p, pic, R, 1.5, Color32::from_rgb(255, 89, 100));
    } else if resp.hovered() {
        outline(p, pic, R, 1.0, BORDER_HOT);
    }
    let y = pic.bottom() + 16.0;
    let length = if asset.kind == MediaKind::Photo { String::new() } else { clock(asset.duration) };
    let length_w = text_w(ui, &length, mono(12.5));
    p.text(pos2(r.left() + 2.0, y), Align2::LEFT_CENTER, elide(ui, &asset.name, sb(13.5), r.width() - length_w - 14.0), sb(13.5), TEXT);
    p.text(pos2(r.right() - 2.0, y), Align2::RIGHT_CENTER, &length, mono(12.5), TEXT);
    let detail = match asset.kind {
        MediaKind::Video => format!("Video, {} × {}, {:.0} fps", asset.size.0, asset.size.1, asset.fps),
        MediaKind::Photo => format!("Photo, {} × {}", asset.size.0, asset.size.1),
        MediaKind::Audio => format!("Sound, {} track{}", asset.audio_tracks, if asset.audio_tracks == 1 { "" } else { "s" }),
    };
    let size = disk_size(s, asset).map(bytes).unwrap_or_default();
    let p = ui.painter();
    p.circle_filled(pos2(r.left() + 5.0, y + 20.0), 3.5, kind_colour(asset.kind));
    p.text(pos2(r.left() + 14.0, y + 20.0), Align2::LEFT_CENTER, elide(ui, &detail, f(12.0), r.width() - 80.0), f(12.0), DIM);
    p.text(pos2(r.right() - 2.0, y + 20.0), Align2::RIGHT_CENTER, &size, f(12.0), FAINT);
    let at = places(s, asset);
    let (label, fill, ink) = match (missing, at.is_empty()) {
        (true, true) => ("Missing".to_owned(), Color32::from_rgb(58, 21, 25), Color32::from_rgb(255, 154, 161)),
        (true, false) => (format!("Missing, on {}", joined(&at)), Color32::from_rgb(58, 21, 25), Color32::from_rgb(255, 154, 161)),
        (false, true) => ("Not used yet".to_owned(), Color32::TRANSPARENT, FAINT),
        (false, false) => (format!("On {}", joined(&at)), RAISED, TEXT),
    };
    let w = text_w(ui, &label, f(12.0)) + if fill == Color32::TRANSPARENT { 0.0 } else { 16.0 };
    let pill = Rect::from_min_size(pos2(r.left(), y + 34.0), vec2(w.min(r.width()), 22.0));
    p.rect_filled(pill, 5.0, fill);
    p.text(pos2(pill.left() + if fill == Color32::TRANSPARENT { 2.0 } else { 8.0 }, pill.center().y), Align2::LEFT_CENTER, label, f(12.0), ink);
    resp.on_hover_text("Click to choose, Ctrl+click to choose more, double-click to open in the Source monitor, right-click for more")
}

fn choice_bar(ui: &mut Ui, r: Rect, s: &mut State) {
    ui.painter().rect_filled(r, R + 2.0, RAISED);
    let chosen: Vec<MediaAsset> = s.suite.project().doc.media.iter().filter(|m| s.suite.media_chosen.contains(&m.id)).cloned().collect();
    let mut x = r.left() + 12.0;
    for asset in chosen.iter().take(3) {
        let thumb = Rect::from_min_size(pos2(x, r.center().y - 18.0), vec2(64.0, 36.0));
        ui.painter().rect_filled(thumb, 4.0, SUNK);
        if let Some(texture) = s.suite.thumbs.get(&asset.path) {
            picture(ui, thumb, texture, 4.0);
        } else {
            ui.painter().circle_filled(thumb.center(), 4.0, kind_colour(asset.kind));
        }
        x = thumb.right() + 6.0;
    }
    let total: i64 = chosen.iter().filter(|m| m.kind != MediaKind::Photo).map(|m| m.duration).sum();
    let size: u64 = chosen.iter().filter_map(|m| s.suite.disk_sizes.get(&m.path).copied().flatten()).sum();
    let mut row = Row(r.shrink2(vec2(12.0, 14.0)));
    let clear_w = button_w(ui, "", "Clear", false);
    if button(ui, row.right(clear_w), "media-clear", "", "Clear", false, Kind::Ghost).clicked() {
        s.suite.media_chosen.clear();
    }
    row.right(8.0);
    let ids: Vec<u64> = chosen.iter().map(|m| m.id).collect();
    let mut target = None;
    for page in [Page::Focus, Page::Fx, Page::Spectrum, Page::Studio] {
        let w = button_w(ui, "", page.name(), false);
        let cell = row.right(w);
        let resp = ui.interact(cell, ui.scope_id().with(("media-send", page.name())), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Send to {}", page.name())));
        let (fill, ink) = match (page == Page::Studio, resp.hovered()) {
            (true, false) => (PRIMARY, INK),
            (true, true) => (Color32::from_gray(220), INK),
            (false, false) => (LIFTED, TEXT),
            (false, true) => (Color32::from_gray(58), TEXT),
        };
        ui.painter().rect_filled(cell, cell.height() / 2.0, fill);
        ui.painter().text(cell.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, page.name(), sb(13.5), ink);
        if resp.on_hover_text(format!("Put the chosen files on the timeline (or choose their clips there) and open {}", page.name())).clicked() {
            target = Some(page);
        }
        row.right(6.0);
    }
    let send_w = text_w(ui, "Send to", f(13.0));
    ui.painter().text(row.right(send_w + 6.0).left_center(), Align2::LEFT_CENTER, "Send to", f(13.0), DIM);
    let text_left = x + 12.0;
    let room = row.0.right() - text_left - 16.0;
    let names = chosen.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", ");
    let mut parts = vec![names];
    if total > 0 {
        parts.push(format!("{} in all", clock(total)));
    }
    if size > 0 {
        parts.push(bytes(size));
    }
    let p = ui.painter();
    p.text(pos2(text_left, r.center().y - 10.0), Align2::LEFT_CENTER, format!("{} chosen", chosen.len()), sb(14.0), TEXT);
    p.text(pos2(text_left, r.center().y + 10.0), Align2::LEFT_CENTER, elide(ui, &parts.join(" · "), f(12.5), room), f(12.5), DIM);
    if let Some(page) = target {
        send(s, &ids, page);
    }
}
