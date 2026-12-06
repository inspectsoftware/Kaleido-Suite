//! The window's frame: the top bar with the pages in its middle, and the Home page.
use crate::{
    doc::{Doc, MediaKind, secs},
    kit::*,
    state::{Action, Page, State},
    suite::{export_now, open_saved, recycle_project, redo, stop_playing, undo},
    suite_state::{JobState, ProjectKind, SavedProject, saved_projects},
};
use eframe::egui::*;
use std::path::PathBuf;

pub const BAR_HEIGHT: f32 = 44.0;

const NEWS: [(&str, &str, Option<Page>); 7] = [
    ("Pages", "Home, Media, Studio, Spectrum, FX and Focus on one project", Some(Page::Studio)),
    ("Stills and a wipe", "Compare a grade with a still or the frame before it", Some(Page::Spectrum)),
    ("An effects library", "Click or drag every look, effect and preset", Some(Page::Fx)),
    ("Photo projects", "Crop, straighten, mend spots, export a JPEG", Some(Page::Focus)),
    ("Steady and even", "Stabilise shaky clips and take out flicker", Some(Page::Focus)),
    ("HDR highlights", "PQ and HLG masters keep light past white", None),
    ("Source beside program", "Mark a part without losing sight of the cut", Some(Page::Studio)),
];

fn glyph(page: Page) -> &'static str {
    match page {
        Page::Home => "\u{E80F}",
        Page::Media => "\u{E8A9}",
        Page::Studio => "\u{E714}",
        Page::Spectrum => "\u{E790}",
        Page::Fx => "\u{E945}",
        Page::Focus => "\u{E7A8}",
    }
}

fn logo(ui: &Ui, r: Rect) {
    let ico: &[u8] = include_bytes!("../assets/icon.ico");
    let word = |at: usize| u32::from_le_bytes([ico[at], ico[at + 1], ico[at + 2], ico[at + 3]]) as usize;
    let sizes = (0..usize::from(u16::from_le_bytes([ico[4], ico[5]]))).map(|i| 6 + 16 * i).map(|e| (if ico[e] == 0 { 256 } else { usize::from(ico[e]) }, word(e + 12), word(e + 8)));
    let px = r.width() * ui.pixels_per_point();
    let Some((side, at, len)) = sizes.clone().filter(|(side, ..)| *side as f32 >= px).min_by_key(|(side, ..)| *side).or_else(|| sizes.max_by_key(|(side, ..)| *side)) else { return };
    let id = Id::unique(("shell-logo", side));
    let texture = ui.data(|d| d.get_temp::<TextureHandle>(id)).unwrap_or_else(|| {
        let png = eframe::icon_data::from_png_bytes(&ico[at..at + len]).expect("the bundled icon holds valid PNGs");
        let texture = ui.ctx().load_texture("shell-logo", ColorImage::from_rgba_unmultiplied([png.width as usize, png.height as usize], &png.rgba), TextureOptions::LINEAR);
        ui.data_mut(|d| d.insert_temp(id, texture.clone()));
        texture
    });
    ui.painter().image(texture.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
}

/// The files in Media that no clip on the timeline uses.
pub(crate) fn unused_media(doc: &Doc) -> usize {
    doc.media.iter().filter(|m| !doc.video_clips().any(|c| c.asset_id == m.id) && !doc.audio_clips().any(|c| c.path == m.path)).count()
}

pub(crate) fn length(ticks: i64) -> String {
    let all = secs(ticks).round().max(0.0) as u32;
    format!("{}:{:02}", all / 60, all % 60)
}

/// One line about the page that is open, beside its name.
fn summary(s: &State) -> String {
    let proj = s.suite.project();
    let doc = &proj.doc;
    match s.page {
        Page::Home => {
            let count = s.suite.saved.as_ref().map_or(0, |(_, list)| list.len()).max(s.suite.projects.len());
            format!("{count} project{} on this PC. {} is open.", if count == 1 { "" } else { "s" }, proj.name)
        }
        Page::Media => {
            let count = |kind: MediaKind| doc.media.iter().filter(|m| m.kind == kind).count();
            let unused = unused_media(doc);
            let many = |n: usize, one: &str, more: &str| format!("{n} {}", if n == 1 { one } else { more });
            format!(
                "{}: {}, {}, {}. {unused} not on a timeline yet.",
                many(doc.media.len(), "file", "files"),
                many(count(MediaKind::Video), "video", "videos"),
                many(count(MediaKind::Photo), "photo", "photos"),
                many(count(MediaKind::Audio), "sound", "sounds")
            )
        }
        Page::Studio => format!("{}, {} clips, {} long", proj.sequence_name, doc.video_clips().count() + doc.audio_clips().count() + doc.text_clips().count(), length(s.suite.duration())),
        Page::Spectrum => "The colour of each clip, its looks and the scopes".to_owned(),
        Page::Fx => "Effects, presets and compositing with nodes".to_owned(),
        Page::Focus => "Corrections: shape, light, spots, steadiness".to_owned(),
    }
}

/// The top bar: the mark, the page's name and its summary on the left, the pages in the
/// middle, and the project, undo, redo, the export queue and Export on the right.
pub fn top_bar(ui: &mut Ui, r: Rect, s: &mut State) {
    let mark = Rect::from_center_size(pos2(r.left() + 16.0, r.center().y), vec2(30.0, 30.0));
    let mark_resp = ui.interact(mark, ui.scope_id().with("shell-mark"), Sense::click());
    mark_resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Kaleido Suite, Home"));
    logo(ui, mark.shrink(1.0));
    let look = skin(ui);
    let (group_fill, cell_on, cell_hover, ink_on, ink_off, title_ink) = match look {
        Skin::Studio => (studio::WELL, studio::TEAL_ON, studio::HOVER, studio::TEXT_HI, studio::DIM, studio::TEXT_HI),
        Skin::Wall => (PANEL, RAISED, RAISED, TEXT, DIM, TEXT),
    };
    if mark_resp.clicked() {
        s.page = Page::Home;
    }

    let title_end = mark.right() + 10.0 + text_w(ui, s.page.name(), sb(19.0)) + 16.0;
    let switcher_w = (text_w(ui, &s.suite.project().name, f(13.5)) + 44.0).clamp(110.0, 220.0);
    let jobs_w = if s.suite.jobs.is_empty() { 0.0 } else { 100.0 };
    let right_start = r.right() - 4.0 - (92.0 + 6.0 + jobs_w + 60.0 + 6.0 + switcher_w) - 28.0;
    let full: Vec<f32> = Page::ALL.iter().map(|p| 46.0 + text_w(ui, p.name(), sb(13.0))).collect();
    let labelled = full.iter().sum::<f32>() + 8.0 <= right_start - title_end;
    let widths: Vec<f32> = if labelled { full } else { vec![40.0; Page::ALL.len()] };
    let group_w = widths.iter().sum::<f32>() + 8.0;
    let centred = r.center().x - group_w / 2.0;
    let left = centred.min(right_start - group_w).max(title_end);
    let group = Rect::from_min_size(pos2(left, r.center().y - 18.0), vec2(group_w, 36.0));
    if look == Skin::Studio {
        ui.painter().rect(group, 4.0, group_fill, Stroke::new(1.0, studio::RULE), StrokeKind::Inside);
    } else {
        ui.painter().rect_filled(group, R + 2.0, group_fill);
    }
    let mut x = group.left() + 4.0;
    for (page, w) in Page::ALL.into_iter().zip(&widths) {
        let cell = Rect::from_min_size(pos2(x, group.top() + 3.0), vec2(*w, 30.0));
        let resp = ui.interact(cell, ui.scope_id().with(("shell-page", page.name())), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, page.name()));
        let on = s.page == page;
        let cell_r = if look == Skin::Studio { studio::R_TOOL } else { R - 1.0 };
        if on || resp.hovered() {
            ui.painter().rect_filled(cell, cell_r, if on { cell_on } else { cell_hover });
        }
        if on {
            match look {
                Skin::Studio => outline(ui.painter(), cell, cell_r, 1.0, studio::TEAL_EDGE),
                Skin::Wall => outline(ui.painter(), cell, cell_r, 1.5, LIT),
            }
        }
        let ink = if on || resp.hovered() { ink_on } else { ink_off };
        if labelled {
            ui.painter().text(pos2(cell.left() + 14.0, cell.center().y), Align2::LEFT_CENTER, glyph(page), icon(14.0), ink);
            ui.painter().text(pos2(cell.left() + 36.0, cell.center().y - 1.0), Align2::LEFT_CENTER, page.name(), sb(13.0), ink);
        } else {
            ui.painter().text(cell.center(), Align2::CENTER_CENTER, glyph(page), icon(15.0), ink);
        }
        let resp = if labelled { resp } else { resp.on_hover_text(format!("{} (Shift+{})", page.name(), page.index() + 1)) };
        if resp.clicked() {
            s.page = page;
            s.suite.mark_dirty();
        }
        x += w;
    }

    let mut row = Row(Rect::from_min_max(pos2(group.right() + 16.0, r.top()), pos2(r.right() - 4.0, r.bottom())));
    let export_r = row.right(92.0).shrink2(vec2(0.0, 6.0));
    let export = ui.interact(export_r, ui.scope_id().with("shell-export"), Sense::click());
    export.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Export"));
    let export_round = if look == Skin::Studio { 3.0 } else { export_r.height() / 2.0 };
    ui.painter().rect_filled(export_r, export_round, if export.hovered() { Color32::from_gray(220) } else { LIT });
    ui.painter().text(export_r.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, "Export", sb(13.5), INK);
    if export.on_hover_text("Export this project: video, a master, a still or its sound").clicked() {
        export_now(s);
    }
    row.right(6.0);
    let running = s.suite.jobs.iter().find_map(|j| if let JobState::Running(p) = j.state { Some(p) } else { None });
    let waiting = s.suite.jobs.iter().filter(|j| !j.finished()).count();
    if !s.suite.jobs.is_empty() {
        let jobs_r = row.right(if running.is_some() { 96.0 } else { 70.0 });
        let resp = ui.interact(jobs_r.shrink2(vec2(0.0, 6.0)), ui.scope_id().with("shell-jobs"), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Exports"));
        if resp.hovered() {
            ui.painter().rect_filled(jobs_r.shrink2(vec2(0.0, 6.0)), R, RAISED);
        }
        match running {
            Some(p) => {
                ui.painter().text(pos2(jobs_r.left() + 10.0, jobs_r.center().y), Align2::LEFT_CENTER, format!("{:.0}%", p * 100.0), mono(12.0), TEXT);
                let track = Rect::from_min_size(pos2(jobs_r.left() + 48.0, jobs_r.center().y - 1.5), vec2(38.0, 3.0));
                ui.painter().rect_filled(track, 1.5, RAISED);
                ui.painter().rect_filled(Rect::from_min_size(track.min, vec2(track.width() * p.clamp(0.0, 1.0), 3.0)), 1.5, LIT);
            }
            None => drop(ui.painter().text(jobs_r.center(), Align2::CENTER_CENTER, "Exports", f(12.5), DIM)),
        }
        let hint = if waiting > 1 { format!("{waiting} exports in the queue") } else { "The exports of this session".to_owned() };
        if resp.on_hover_text(hint).clicked() {
            s.suite.jobs_open ^= true;
        }
        s.suite.jobs_anchor = jobs_r.right_bottom();
        row.right(4.0);
    }
    let (can_undo, can_redo) = (s.suite.project().can_undo(), s.suite.project().can_redo());
    let redo_r = row.right(30.0);
    let undo_r = row.right(30.0);
    if icon_button(ui, redo_r, "shell-redo", ico::REDO).on_hover_text("Redo (Ctrl+Shift+Z)").clicked() && can_redo {
        redo(s);
    }
    if icon_button(ui, undo_r, "shell-undo", ico::UNDO).on_hover_text("Undo (Ctrl+Z)").clicked() && can_undo {
        undo(s);
    }
    row.right(6.0);
    project_switcher(ui, &mut row, s);

    let title_x = mark.right() + 10.0;
    let title = s.page.name();
    let title_w = text_w(ui, title, sb(19.0));
    ui.painter().text(pos2(title_x, r.center().y - 1.0), Align2::LEFT_CENTER, title, sb(19.0), title_ink);
    let room = group.left() - 20.0 - (title_x + title_w + 12.0);
    if room > 40.0 {
        let line = summary(s);
        let shown = elide(ui, &line, f(13.0), room);
        let at = Rect::from_min_size(pos2(title_x + title_w + 12.0, r.center().y - 10.0), vec2(room, 20.0));
        ui.painter().text(at.left_center() - vec2(0.0, 1.0), Align2::LEFT_CENTER, &shown, f(13.0), DIM);
        if shown != line {
            ui.interact(at, ui.scope_id().with("shell-summary"), Sense::hover()).on_hover_text(line);
        }
    }
}

fn project_switcher(ui: &mut Ui, row: &mut Row, s: &mut State) {
    let active = s.suite.active_project;
    let name = s.suite.project().name.clone();
    let w = (text_w(ui, &name, f(13.5)) + 44.0).clamp(110.0, 220.0);
    let r = row.right(w).shrink2(vec2(0.0, 6.0));
    if s.suite.renaming == Some(active) {
        let mut edit = ui.new_child(UiBuilder::new().max_rect(r.shrink2(vec2(10.0, 4.0))).layout(Layout::left_to_right(Align::Center)));
        ui.painter().rect_filled(r, R, SUNK);
        let field = &mut s.suite.projects[active].name;
        let resp = edit.add(TextEdit::singleline(field).frame(Frame::NONE).desired_width(r.width() - 20.0).font(f(13.5)).text_color(TEXT));
        if !resp.has_focus() && !resp.lost_focus() {
            resp.request_focus();
        }
        if resp.lost_focus() || ui.input(|i| i.key_pressed(Key::Enter)) {
            s.suite.renaming = None;
            let proj = &mut s.suite.projects[active];
            let name = proj.name.trim().to_owned();
            proj.name = if name.is_empty() { proj.export.timeline_name.clone() } else { name };
            if proj.export.name == proj.export.timeline_name {
                proj.export.name = proj.name.clone();
            }
            proj.export.timeline_name = proj.name.clone();
        }
        return;
    }
    let resp = button(ui, r, "shell-project", "", &elide(ui, &name, f(13.5), w - 44.0), true, Kind::Plain).on_hover_text("Switch, start, open, rename or close a project");
    let open: Vec<String> = s.suite.projects.iter().map(|p| p.name.clone()).collect();
    let count = open.len();
    let mut opts: Vec<&str> = open.iter().map(String::as_str).collect();
    opts.extend(["New project", "Open a photo", "Open a saved project…", "Rename this project"]);
    if count > 1 {
        opts.push("Close this project");
    }
    match popup(ui, &resp, r, &opts, active) {
        Some(i) if i < count => {
            if i != active {
                stop_playing(s);
                s.suite.switch_project(i);
            }
        }
        Some(i) => match i - count {
            0 => {
                stop_playing(s);
                let taken: Vec<String> = saved_projects(&s.projects_folder).into_iter().map(|p| p.name).collect();
                s.suite.new_project(&taken);
                s.page = Page::Media;
            }
            1 => s.actions.push(Action::OpenPhoto),
            2 => s.suite.projects_list = Some(saved_projects(&s.projects_folder)),
            3 => s.suite.renaming = Some(active),
            _ => close_project(s, active),
        },
        None => {}
    }
}

fn close_project(s: &mut State, idx: usize) {
    stop_playing(s);
    s.suite.settle(false);
    let folder = s.projects_folder.clone();
    let project = &mut s.suite.projects[idx];
    match project.save(&folder) {
        Ok(_) => {
            s.suite.close_project(idx);
        }
        Err(why) => {
            let why = format!("Could not save {}, so it stays open: {why}", project.name);
            s.say(why, true);
        }
    }
}

/// The saved projects, read from disk at most every few seconds.
fn saved(s: &mut State) -> Vec<SavedProject> {
    let stale = s.suite.saved.as_ref().is_none_or(|(at, _)| s.t - at > 5.0);
    if stale {
        s.suite.saved = Some((s.t, saved_projects(&s.projects_folder)));
    }
    s.suite.saved.as_ref().map(|(_, list)| list.clone()).unwrap_or_default()
}

struct Tile {
    name: String,
    note: String,
    when: String,
    cover: Option<PathBuf>,
    file: Option<PathBuf>,
    photo: bool,
}

fn cover_texture(s: &mut State, cover: &Option<PathBuf>) -> Option<TextureHandle> {
    let path = cover.as_ref()?;
    if let Some(texture) = s.suite.thumbs.get(path) {
        return Some(texture.clone());
    }
    if s.suite.covers_asked.insert(path.clone()) {
        s.actions.push(Action::LoadMedia(path.clone()));
    }
    None
}

fn tile(ui: &mut Ui, r: Rect, s: &mut State, t: &Tile, salt: &str, big: bool) -> Response {
    let picture_h = if big { r.height() - 64.0 } else { r.height() - 50.0 };
    let pic = Rect::from_min_size(r.min, vec2(r.width(), picture_h.max(40.0)));
    let resp = ui.interact(r, ui.scope_id().with(("home-tile", salt)), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, &t.name));
    ui.painter().rect_filled(pic, R, SUNK);
    match cover_texture(s, &t.cover) {
        Some(texture) => cover(ui.painter(), pic, &texture, R),
        None => {
            let mark = if t.photo { ico::CAMERA } else { ico::VIDEO };
            ui.painter().text(pic.center(), Align2::CENTER_CENTER, mark, icon(22.0), FAINT);
        }
    }
    if resp.hovered() {
        outline(ui.painter(), pic, R, 1.5, LIT);
    }
    let name_y = pic.bottom() + if big { 18.0 } else { 16.0 };
    let name_font = if big { sb(16.0) } else { sb(14.0) };
    let right_room = if big { 120.0 } else { text_w(ui, &t.when, f(12.0)) + 12.0 };
    let p = ui.painter();
    p.text(pos2(r.left() + 4.0, name_y), Align2::LEFT_CENTER, elide(ui, &t.name, name_font.clone(), r.width() - right_room - 8.0), name_font, TEXT);
    p.text(pos2(r.left() + 4.0, name_y + 20.0), Align2::LEFT_CENTER, elide(ui, &t.note, f(12.0), r.width() - right_room - 8.0), f(12.0), DIM);
    if !big {
        p.text(pos2(r.right() - 4.0, name_y + 10.0), Align2::RIGHT_CENTER, &t.when, f(12.0), FAINT);
    }
    resp
}

fn current_tile(s: &State) -> Tile {
    let proj = s.suite.project();
    let doc = &proj.doc;
    let cover = doc.media.iter().find(|m| m.kind != MediaKind::Audio).map(|m| m.path.clone());
    let photo = proj.kind == ProjectKind::Photo;
    let note = if photo {
        doc.media.first().map_or_else(|| "Photo".to_owned(), |m| format!("Photo, {} × {}", m.size.0, m.size.1))
    } else {
        let clips = doc.video_clips().count() + doc.audio_clips().count() + doc.text_clips().count();
        format!("{clips} clip{}, {} long", if clips == 1 { "" } else { "s" }, length(s.suite.duration()))
    };
    let when = proj.file.as_ref().and_then(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok()).map_or_else(|| "not saved yet".to_owned(), |m| format!("edited {}", crate::suite::ago(m)));
    Tile { name: proj.name.clone(), note: format!("{note}, {when}"), when, cover, file: proj.file.clone(), photo }
}

fn saved_tile(saved: &SavedProject) -> Tile {
    let note = if saved.photo { "Photo".to_owned() } else { format!("{} clip{}", saved.clips, if saved.clips == 1 { "" } else { "s" }) };
    Tile { name: saved.name.clone(), note, when: crate::suite::ago(saved.modified), cover: saved.cover.clone(), file: Some(saved.file.clone()), photo: saved.photo }
}

fn continue_in(s: &mut State, photo: bool) {
    s.page = if photo { Page::Focus } else { Page::Studio };
    s.suite.mark_dirty();
}

/// Home: the program drawn as a blueprint, the projects to go back to, what is new, the
/// exports of this session and the settings.
pub fn home_page(ui: &mut Ui, work: Rect, s: &mut State) {
    let band_h = (work.height() * 0.3).clamp(190.0, 270.0);
    let band = Rect::from_min_size(work.min, vec2(work.width(), band_h));
    blueprint(ui, band, s);

    let rest_top = band.bottom() + GAP * 3.0;
    let lower_h = ((work.bottom() - rest_top) * 0.42).clamp(200.0, 300.0);
    let projects = Rect::from_min_max(pos2(work.left(), rest_top), pos2(work.right(), work.bottom() - lower_h - GAP * 3.0));
    let lower = Rect::from_min_max(pos2(work.left(), projects.bottom() + GAP * 3.0), work.max);

    let current = current_tile(s);
    let list = saved(s);
    let others: Vec<Tile> = list.iter().filter(|p| Some(&p.file) != current.file.as_ref()).take(3).map(saved_tile).collect();

    let big_w = (projects.height() - 64.0) * 16.0 / 9.0;
    let big_w = big_w.min(projects.width() * 0.34);
    let big = Rect::from_min_size(projects.min, vec2(big_w, projects.height()));
    let mut rename = false;
    let resp = tile(ui, big, s, &current, "current", true);
    resp.context_menu(|ui| {
        if ui.button("Continue").clicked() {
            continue_in(s, current.photo);
            ui.close();
        }
        if ui.button("Rename").clicked() {
            rename = true;
            ui.close();
        }
        if let Some(folder) = current.file.as_ref().and_then(|f| f.parent())
            && ui.button("Show its folder").clicked()
        {
            s.actions.push(Action::Open(folder.to_path_buf()));
            ui.close();
        }
    });
    if resp.clicked() {
        continue_in(s, current.photo);
    }
    if rename {
        s.suite.renaming = Some(s.suite.active_project);
    }
    let go = Rect::from_min_size(pos2(big.right() - 104.0, big.bottom() - 52.0), vec2(100.0, 34.0));
    let go_resp = ui.interact(go, ui.scope_id().with("home-continue"), Sense::click());
    go_resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Continue"));
    ui.painter().rect_filled(go, go.height() / 2.0, if go_resp.hovered() { Color32::from_gray(220) } else { LIT });
    ui.painter().text(go.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, "Continue", sb(14.0), INK);
    if go_resp.on_hover_text("Back to where you were in this project").clicked() {
        continue_in(s, current.photo);
    }

    let right = Rect::from_min_max(pos2(big.right() + 24.0, projects.top()), projects.max);
    let head = Rect::from_min_size(right.min, vec2(right.width(), 32.0));
    ui.painter().text(head.left_center(), Align2::LEFT_CENTER, "Recent projects", sb(14.0), TEXT);
    let mut actions = Row(head);
    let all_w = button_w(ui, "", "All projects", false);
    if button(ui, actions.right(all_w), "home-all", "", "All projects", false, Kind::Plain).on_hover_text("Every saved project, to open or to move to the Recycle Bin").clicked() {
        s.suite.projects_list = Some(list.clone());
    }
    actions.right(6.0);
    let photo_w = button_w(ui, ico::CAMERA, "Photo", false);
    if button(ui, actions.right(photo_w), "home-photo", ico::CAMERA, "Photo", false, Kind::Plain).on_hover_text("Work on a photo in a project of its own, on the Focus page").clicked() {
        s.actions.push(Action::OpenPhoto);
    }
    actions.right(6.0);
    let new_w = button_w(ui, ico::PLUS, "New", false);
    if button(ui, actions.right(new_w), "home-new", ico::PLUS, "New", false, Kind::Plain).on_hover_text("Start a new project and add its media").clicked() {
        stop_playing(s);
        let taken: Vec<String> = list.iter().map(|p| p.name.clone()).collect();
        s.suite.new_project(&taken);
        s.page = Page::Media;
    }
    let grid = Rect::from_min_max(pos2(right.left(), head.bottom() + 12.0), right.max);
    let cols = 3usize;
    let gap = 16.0;
    let cell_w = (grid.width() - gap * (cols as f32 - 1.0)) / cols as f32;
    let cell_h = (cell_w * 9.0 / 16.0 + 50.0).min(grid.height());
    if others.is_empty() {
        ui.painter().text(grid.left_top() + vec2(0.0, 14.0), Align2::LEFT_TOP, "Your other projects will show here. Projects save themselves as you edit.", f(13.0), FAINT);
    }
    let mut pick = None;
    let mut recycle = None;
    for (i, t) in others.iter().enumerate() {
        let cell = Rect::from_min_size(pos2(grid.left() + i as f32 * (cell_w + gap), grid.top()), vec2(cell_w, cell_h));
        let resp = tile(ui, cell, s, t, &t.name, false);
        if resp.clicked() {
            pick = Some((t.file.clone(), t.photo));
        }
        resp.context_menu(|ui| {
            if ui.button("Open").clicked() {
                pick = Some((t.file.clone(), t.photo));
                ui.close();
            }
            if let Some(folder) = t.file.as_ref().and_then(|f| f.parent())
                && ui.button("Show its folder").clicked()
            {
                s.actions.push(Action::Open(folder.to_path_buf()));
                ui.close();
            }
            if ui.button("Move to the Recycle Bin").clicked() {
                recycle = t.file.clone();
                ui.close();
            }
        });
    }
    if let Some(file) = recycle {
        recycle_project(s, &file);
    }
    if let Some((Some(file), photo)) = pick
        && open_saved(s, &file)
    {
        continue_in(s, photo);
    }

    let third = (lower.width() - 2.0 * GAP * 2.0) / 3.0;
    let news_r = Rect::from_min_size(lower.min, vec2(third + 120.0, lower.height()));
    let exports_r = Rect::from_min_size(pos2(news_r.right() + GAP * 2.0, lower.top()), vec2(third - 120.0, lower.height()));
    let settings_r = Rect::from_min_max(pos2(exports_r.right() + GAP * 2.0, lower.top()), lower.max);
    news(ui, news_r, s);
    exports(ui, exports_r, s);
    settings(ui, settings_r, s);
}

fn card_head(ui: &Ui, r: Rect, title: &str) -> Rect {
    card(ui, r, PANEL);
    ui.painter().text(r.left_top() + vec2(16.0, 22.0), Align2::LEFT_CENTER, title, sb(14.0), TEXT);
    Rect::from_min_max(r.left_top() + vec2(16.0, 42.0), r.max - vec2(16.0, 12.0))
}

fn news(ui: &mut Ui, r: Rect, s: &mut State) {
    let inner = card_head(ui, r, &format!("New in {}", env!("CARGO_PKG_VERSION")));
    let rows = ((inner.height() / 30.0).floor() as usize).min(NEWS.len());
    for (i, (name, what, page)) in NEWS.iter().take(rows).enumerate() {
        let row = Rect::from_min_size(pos2(inner.left(), inner.top() + i as f32 * 30.0), vec2(inner.width(), 30.0));
        let p = ui.painter();
        p.text(row.left_center(), Align2::LEFT_CENTER, *name, f(13.0), TEXT);
        let name_col = 170.0;
        p.text(pos2(row.left() + name_col, row.center().y), Align2::LEFT_CENTER, elide(ui, what, f(13.0), row.width() - name_col - 60.0), f(13.0), DIM);
        if let Some(page) = page {
            let link = Rect::from_min_max(pos2(row.right() - 50.0, row.top()), row.max);
            if text_action(ui, link, ("home-news", *name), "Open").on_hover_text(format!("Go to {}", page.name())).clicked() {
                s.page = *page;
            }
        }
    }
}

fn text_action(ui: &Ui, r: Rect, salt: impl Salt, label: &str) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    let font = sb(13.0);
    let at = pos2(r.right(), r.center().y);
    ui.painter().text(at, Align2::RIGHT_CENTER, label, font.clone(), TEXT);
    if resp.hovered() {
        let w = text_w(ui, label, font);
        ui.painter().hline((at.x - w)..=at.x, at.y + 9.0, Stroke::new(1.0, TEXT));
    }
    resp
}

fn exports(ui: &mut Ui, r: Rect, s: &mut State) {
    let inner = card_head(ui, r, "Exports");
    if s.suite.jobs.is_empty() {
        let text = ui.painter().layout("Nothing exported since Suite started. Export reaches every page from the top bar.".to_owned(), f(13.0), FAINT, inner.width());
        ui.painter().galley(inner.min + vec2(0.0, 4.0), text, FAINT);
        return;
    }
    let rows = (inner.height() / 46.0).floor() as usize;
    let jobs: Vec<(String, String, Option<f32>, PathBuf)> = s
        .suite
        .jobs
        .iter()
        .rev()
        .take(rows)
        .map(|j| {
            let name = j.output.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let (state, part) = match &j.state {
                JobState::Waiting => ("Waiting its turn".to_owned(), None),
                JobState::Running(p) => (format!("Exporting, {:.0}%", p * 100.0), Some(*p)),
                JobState::Done => ("Done".to_owned(), None),
                JobState::Failed(why) => (format!("Failed: {why}"), None),
                JobState::Cancelled => ("Cancelled".to_owned(), None),
            };
            (name, state, part, j.output.parent().map(|p| p.to_path_buf()).unwrap_or_default())
        })
        .collect();
    for (i, (name, state, part, folder)) in jobs.iter().enumerate() {
        let row = Rect::from_min_size(pos2(inner.left(), inner.top() + i as f32 * 46.0), vec2(inner.width(), 46.0));
        let p = ui.painter();
        p.text(pos2(row.left(), row.top() + 10.0), Align2::LEFT_CENTER, elide(ui, name, f(13.0), row.width() - 60.0), f(13.0), TEXT);
        p.text(pos2(row.left(), row.top() + 29.0), Align2::LEFT_CENTER, elide(ui, state, f(12.0), row.width() - 60.0), f(12.0), DIM);
        if let Some(part) = part {
            let track = Rect::from_min_size(pos2(row.left(), row.top() + 40.0), vec2(row.width() - 60.0, 2.0));
            p.rect_filled(track, 1.0, RAISED);
            p.rect_filled(Rect::from_min_size(track.min, vec2(track.width() * part.clamp(0.0, 1.0), 2.0)), 1.0, LIT);
        }
        let link = Rect::from_min_max(pos2(row.right() - 50.0, row.top()), pos2(row.right(), row.top() + 20.0));
        if text_action(ui, link, ("home-export", i), "Show").on_hover_text("Open the folder it is in").clicked() {
            s.actions.push(Action::Open(folder.clone()));
        }
    }
}

fn settings(ui: &mut Ui, r: Rect, s: &mut State) {
    let inner = card_head(ui, r, "Settings");
    let mut y = inner.top();
    let mut line = |ui: &Ui, label: &str| {
        let row = Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), 30.0));
        ui.painter().text(row.left_center(), Align2::LEFT_CENTER, label, f(13.0), DIM);
        y += 30.0;
        row
    };
    let folder = s.suite.default_export_folder.file_name().map_or_else(|| s.suite.default_export_folder.display().to_string(), |n| n.to_string_lossy().into_owned());
    let row = line(ui, "Exports go to");
    let link = Rect::from_min_max(pos2(row.center().x, row.top()), row.max);
    if text_action(ui, link, "home-folder", &elide(ui, &folder, sb(13.0), link.width())).on_hover_text(s.suite.default_export_folder.display().to_string()).clicked() {
        s.actions.push(Action::PickExportFolder);
    }
    let row = line(ui, "Snap clips to edges");
    if toggle(ui, Rect::from_min_size(pos2(row.right() - 34.0, row.center().y - 10.0), vec2(34.0, 20.0)), "home-snap", s.suite.snapping) {
        s.suite.snapping ^= true;
    }
    let row = line(ui, "Preview from proxies");
    let proxies = s.suite.project().use_proxies;
    if toggle(ui, Rect::from_min_size(pos2(row.right() - 34.0, row.center().y - 10.0), vec2(34.0, 20.0)), "home-proxies", proxies) {
        s.suite.project_mut().use_proxies ^= true;
        s.suite.mark_dirty();
    }
    let row = line(ui, "Shortcuts");
    let label = format!("{} commands", crate::keys::Command::ALL.len());
    if text_action(ui, row, "home-shortcuts", &label).on_hover_text("See every shortcut and set your own").clicked() {
        s.shortcuts_open = true;
    }
    let row = line(ui, &format!("Version {}", env!("CARGO_PKG_VERSION")));
    if text_action(ui, row, "home-update", "Check for updates").clicked() {
        s.actions.push(Action::CheckUpdate);
    }
}

fn iso(o: Pos2, k: f32, x: f32, y: f32) -> Pos2 {
    o + vec2((x - y) * 0.866, (x + y) * 0.5) * k
}

/// The program drawn as an exploded blueprint: the viewer, the side panels and the
/// timeline as three planes with callouts, and a key of the pages to open.
fn blueprint(ui: &mut Ui, r: Rect, s: &mut State) {
    card(ui, r, INSET);
    let p = ui.painter().with_clip_rect(r);
    let mut y = r.top() + 10.0;
    while y < r.bottom() {
        let mut x = r.left() + 10.0;
        while x < r.right() {
            p.rect_filled(Rect::from_center_size(pos2(x, y), vec2(1.5, 1.5)), 0.0, Color32::from_gray(38));
            x += 20.0;
        }
        y += 20.0;
    }
    let line = Stroke::new(1.2, Color32::from_gray(230));
    let fine = Stroke::new(1.0, Color32::from_gray(140));
    let label_font = f(11.0);
    let key_w = 170.0;
    let draw_w = r.width() - key_w - 40.0;
    let (w, h) = (300.0, 170.0);
    let k = ((r.height() - 70.0) / ((w + h) * 0.5)).min(draw_w / 3.0 / ((w + h) * 0.866) * 0.92);
    let span = (w + h) * 0.866 * k;
    let step = (draw_w - span) / 2.0;
    let top = r.top() + 40.0;
    let plane = |i: usize| pos2(r.left() + 20.0 + i as f32 * step + h * 0.866 * k, top);
    let outline_plane = |o: Pos2| {
        let pts = vec![iso(o, k, 0.0, 0.0), iso(o, k, w, 0.0), iso(o, k, w, h), iso(o, k, 0.0, h)];
        p.add(Shape::convex_polygon(pts.clone(), Color32::from_gray(10), Stroke::NONE));
        p.add(Shape::closed_line(pts, line));
    };
    let rect_in = |o: Pos2, x: f32, y: f32, rw: f32, rh: f32, stroke: Stroke| {
        p.add(Shape::closed_line(vec![iso(o, k, x, y), iso(o, k, x + rw, y), iso(o, k, x + rw, y + rh), iso(o, k, x, y + rh)], stroke));
    };
    let seg = |o: Pos2, a: (f32, f32), b: (f32, f32), stroke: Stroke| {
        p.line_segment([iso(o, k, a.0, a.1), iso(o, k, b.0, b.1)], stroke);
    };
    let callout = |at: Pos2, text: &str, above: bool| {
        let end = pos2(at.x, if above { r.top() + 26.0 } else { r.bottom() - 22.0 });
        p.line_segment([at, end], fine);
        p.circle_filled(at, 2.5, LIT);
        p.text(end + vec2(0.0, if above { -6.0 } else { 6.0 }), if above { Align2::CENTER_BOTTOM } else { Align2::CENTER_TOP }, text, label_font.clone(), DIM);
    };

    let a = plane(0);
    outline_plane(a);
    rect_in(a, 20.0, 18.0, 260.0, 118.0, fine);
    seg(a, (20.0, 18.0), (280.0, 136.0), fine);
    seg(a, (280.0, 18.0), (20.0, 136.0), fine);
    for i in 0..3 {
        rect_in(a, 110.0 + i as f32 * 30.0, 146.0, 22.0, 14.0, fine);
    }
    callout(iso(a, k, 150.0, 77.0), "VIEWER: SOURCE OR PROGRAM", true);
    let dim_a = iso(a, k, 0.0, -14.0);
    let dim_b = iso(a, k, w, -14.0);
    p.line_segment([dim_a, dim_b], fine);
    p.text(dim_a.lerp(dim_b, 0.5) + vec2(-10.0, -8.0), Align2::CENTER_CENTER, "1920", label_font.clone(), FAINT);

    let b = plane(1);
    outline_plane(b);
    rect_in(b, 10.0, 10.0, 70.0, 150.0, fine);
    for i in 0..4 {
        rect_in(b, 96.0 + (i % 2) as f32 * 58.0, 16.0 + (i / 2) as f32 * 44.0, 50.0, 34.0, fine);
    }
    for i in 0..6 {
        let yy = 18.0 + i as f32 * 24.0;
        seg(b, (220.0, yy), (290.0, yy), fine);
        p.circle_stroke(iso(b, k, 240.0 + (i * 13 % 40) as f32, yy), 2.5, fine);
    }
    callout(iso(b, k, 45.0, 85.0), "MEDIA DRAWER", false);
    callout(iso(b, k, 255.0, 80.0), "INSPECTOR DRAWER", true);

    let c = plane(2);
    outline_plane(c);
    let tracks = s.suite.project().doc.video.len() + s.suite.project().doc.audio.len() + s.suite.project().doc.text.len();
    let lanes = tracks.clamp(3, 6);
    for i in 1..lanes {
        let yy = i as f32 * h / lanes as f32;
        seg(c, (0.0, yy), (w, yy), fine);
    }
    for i in 0..lanes {
        let yy = i as f32 * h / lanes as f32 + 6.0;
        let lane_h = h / lanes as f32 - 12.0;
        let start = 20.0 + (i * 37 % 60) as f32;
        rect_in(c, start, yy, 90.0 + (i * 23 % 70) as f32, lane_h, fine);
    }
    let duration = s.suite.duration().max(1);
    let playhead = (s.suite.project().playhead as f32 / duration as f32).clamp(0.0, 1.0) * w;
    seg(c, (playhead, -6.0), (playhead, h + 6.0), Stroke::new(2.0, LIT));
    callout(iso(c, k, playhead, h * 0.5), &format!("PLAYHEAD AT {}", length(s.suite.project().playhead)), false);
    callout(iso(c, k, w - 30.0, 20.0), &format!("{tracks} TRACKS"), true);

    p.text(r.left_bottom() + vec2(18.0, -14.0), Align2::LEFT_BOTTOM, format!("KALEIDO SUITE {}\nEXPLODED VIEW\nNOT TO SCALE", env!("CARGO_PKG_VERSION")), label_font.clone(), FAINT);

    let key = Rect::from_min_max(pos2(r.right() - key_w, r.top() + 18.0), r.max - vec2(16.0, 12.0));
    p.text(key.left_top(), Align2::LEFT_TOP, "PAGES", label_font.clone(), FAINT);
    let pages = [Page::Media, Page::Studio, Page::Spectrum, Page::Fx, Page::Focus];
    let pitch = ((key.height() - 22.0) / pages.len() as f32).min(36.0);
    for (i, (page, letter)) in pages.into_iter().zip(["A", "B", "C", "D", "E"]).enumerate() {
        let row = Rect::from_min_size(pos2(key.left(), key.top() + 22.0 + i as f32 * pitch), vec2(key.width(), pitch));
        let resp = ui.interact(row, ui.scope_id().with(("home-key", letter)), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{letter} {}", page.name())));
        let c = pos2(row.left() + 11.0, row.center().y);
        p.circle(c, 11.0, if resp.hovered() { LIT } else { INSET }, Stroke::new(1.0, LIT));
        p.text(c, Align2::CENTER_CENTER, letter, sb(11.0), if resp.hovered() { INK } else { TEXT });
        p.text(pos2(row.left() + 32.0, row.center().y), Align2::LEFT_CENTER, page.name(), sb(13.0), TEXT);
        if resp.on_hover_text(format!("Go to {}", page.name())).clicked() {
            s.page = page;
            s.suite.mark_dirty();
        }
    }
}
