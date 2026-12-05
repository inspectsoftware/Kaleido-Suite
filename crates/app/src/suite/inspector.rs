//! The inspector's sections: which a clip has, what each is called and holds, whether
//! the clip has changed it, and the rows that draw it. Every page's inspector is made of
//! them: Spectrum, FX and Focus show a few under each of their tabs.
use super::*;
use crate::{
    doc::{AudioClip, TextClip, VideoClip},
    kit::studio,
    suite_state::{GAIN_DB, lufs_text},
};
use kaleido_suite_media::{
    fx::{Dip, DipColour, TextOverlay},
    mix::Duck,
};

/// One part of a clip's inspector, in the order a video clip lists them.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Section {
    Transform,
    Crop,
    Graph,
    Composite,
    Picture,
    Speed,
    Color,
    Effects,
    Transitions,
    Captions,
    Sound,
    Beats,
    Text,
    Style,
    Position,
    Motion,
}

impl Section {
    pub fn title(self) -> &'static str {
        match self {
            Self::Transform => "Transform",
            Self::Crop => "Crop",
            Self::Graph => "Graph",
            Self::Composite => "Composite",
            Self::Picture => "Picture",
            Self::Speed => "Speed",
            Self::Color => "Color",
            Self::Effects => "Effects",
            Self::Transitions => "Transitions",
            Self::Captions => "Captions",
            Self::Sound => "Sound",
            Self::Beats => "Beats",
            Self::Text => "Text",
            Self::Style => "Style",
            Self::Position => "Position",
            Self::Motion => "Motion",
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Self::Transform | Self::Position => ico::TRANSFORM,
            Self::Crop => ico::CROP,
            Self::Graph => ico::GRAPH,
            Self::Composite => ico::COMPOSITE,
            Self::Picture => ico::PICTURE,
            Self::Speed => ico::SPEED,
            Self::Color => ico::COLOR,
            Self::Effects => ico::EFFECTS,
            Self::Transitions | Self::Motion => ico::TRANSITIONS,
            Self::Captions => ico::CAPTIONS,
            Self::Sound => ico::SOUND,
            Self::Beats => ico::MUSIC,
            Self::Text => ico::TEXT,
            Self::Style => ico::PALETTE,
        }
    }

    pub fn keywords(self) -> &'static [&'static str] {
        match self {
            Self::Transform => &["Add keyframe", "Remove keyframe", "Next keyframe", "Keyframe before", "Ease out of this keyframe", "Position Across", "Position Down", "Scale", "Rotation", "Opacity", "Blend", "Reset layer"],
            Self::Crop => &["Shape", "Crop left", "Crop top", "Crop right", "Crop bottom", "Straighten", "Upright", "Level across", "Lens"],
            Self::Graph => &["Composite this clip with nodes", "Nodes", "Node board", "Node", "Media…", "Make it the output", "Take this node away", "Stop compositing with nodes"],
            Self::Composite => &["Compositing", "Key", "No key", "Green screen", "Blue screen", "Other colour", "Dark parts (luma)", "Red", "Green", "Blue", "Tolerance", "Softness", "Spill removal", "Threshold", "Drop the bright parts instead", "Remove the background (keep people)", "Mask: show only a shape", "Shape", "Across", "Down", "Width", "Height", "Rotation", "Soft edge", "Outside it instead", "Show what is kept, in grey"],
            Self::Picture => &["Light and detail", "Auto enhance", "Clarity", "Dehaze", "Spots", "Mend spots with a click in the viewer", "Mend by", "Spot size", "Reset corrections", "Steady and even", "Stabilise", "Deflicker", "Measure the clip's motion and light", "Clean-up", "Sharpen", "Noise reduction", "Noise reduction over time"],
            Self::Speed => &["Speed", "Play backwards", "Speed curve", "Between frames", "Hold the frame at the playhead"],
            Self::Color => &["Grade this sequence in ACES", "Source colour", "Filter", "Brightness", "Contrast", "Saturation", "Temperature", "Exposure", "Reset color", "Look-up table", "Load a table", "Table strength", "Node", "Clip", "On", "Parallel to the node before", "Show its mask in the viewer", "Qualifier: only some colours", "Hue", "Hue width", "Saturation from", "Saturation to", "Luma from", "Luma to", "Softness", "Window: only part of the picture", "Shape", "Across", "Down", "Width", "Height", "Rotation", "Soft edge", "Outside it instead", "Track it through the clip", "Track again", "Stop following", "Wheels", "Lift", "Gamma", "Gain", "Curves", "Master", "Red", "Green", "Blue", "Reset wheels and curves"],
            Self::Effects => &["Grayscale (B&W)", "Sepia", "Vignette", "Blur", "Reset effects", "Plugin effects", "Add a plugin effect"],
            Self::Transitions => &["In", "Length", "Out", "Black", "White", "Fade in", "Fade out"],
            Self::Captions => &["Captions from transcript…"],
            Self::Sound => &["Separate audio", "Its sound is on", "Select its sound", "Gain", "Mute", "Fade in", "Fade out", DUCK_LABEL, "Target", "Normalize to"],
            Self::Beats => &["Find the beats", "beats marked"],
            Self::Text => &["Text", "Font Size", "Bold", "Font", "Left", "Center", "Right"],
            Self::Style => &["Color", "Outline", "Outline Color", "Outline Width", "Shadow", "Background Box", "Opacity"],
            Self::Position => &["Position X", "Position Y"],
            Self::Motion => &["Comes on", "Goes off", "Motion length"],
        }
    }

    /// The inspector tab of the other pages that holds it, or comes nearest.
    pub fn tab(self) -> InspectorTab {
        match self {
            Self::Transform | Self::Composite => InspectorTab::Layer,
            Self::Crop | Self::Picture => InspectorTab::Focus,
            Self::Graph => InspectorTab::Graph,
            Self::Speed => InspectorTab::Speed,
            Self::Color => InspectorTab::Color,
            Self::Effects | Self::Transitions | Self::Captions => InspectorTab::Effects,
            Self::Sound | Self::Beats => InspectorTab::Sound,
            Self::Text | Self::Style | Self::Position | Self::Motion => InspectorTab::Text,
        }
    }

    /// Whether the selected clip is set differently here than a new clip is.
    pub fn changed(self, doc: &Doc, sel: Selection) -> bool {
        match sel {
            Selection::Video(id) => doc.video_clips().find(|c| c.id == id).is_some_and(|c| self.changes_video(c)),
            Selection::Audio(id) => doc.audio_clips().find(|c| c.id == id).is_some_and(|c| self.changes_audio(c)),
            Selection::Text(id) => doc.text_clips().find(|c| c.id == id).is_some_and(|c| self.changes_text(&c.overlay)),
        }
    }

    fn changes_video(self, clip: &VideoClip) -> bool {
        let (fx, fixed) = (&clip.effects, &clip.correction);
        match self {
            Self::Transform => clip.transform != Transform::default() || !clip.keys.is_empty(),
            Self::Crop => fixed.crop != [0.0, 0.0, 1.0, 1.0] || [fixed.straighten, fixed.vertical, fixed.horizontal, fixed.lens].iter().any(|v| *v != 0.0),
            Self::Graph => clip.graph.is_some(),
            Self::Composite => clip.keyer.is_some() || clip.matte.is_some() || clip.cutout,
            Self::Picture => fixed.clarity != 0.0 || fixed.dehaze != 0.0 || !fixed.spots.is_empty() || clip.stabilise != 0.0 || clip.deflicker || fx.sharpen != 0.0 || fx.denoise != 0.0 || fx.denoise_time != 0.0,
            Self::Speed => clip.pace != Pace::default() || clip.retime != Retime::default(),
            Self::Color => clip.grade != ColorGrade::default() || clip.tone != Tone::default() || clip.lut.is_some() || !clip.nodes.is_empty() || clip.source_colour != SourceColour::default(),
            Self::Effects => fx.grayscale || fx.sepia || fx.vignette >= 1e-4 || fx.blur >= 0.25 || !clip.filters.is_empty(),
            Self::Transitions => clip.transition.is_some() || fx.dip.is_some() || fx.fade_in > 0.0 || fx.fade_out > 0.0,
            Self::Sound => clip.volume != 1.0 || clip.muted || clip.sound_fades != [0.0, 0.0] || clip.duck != Duck::Off,
            Self::Captions | Self::Beats | Self::Text | Self::Style | Self::Position | Self::Motion => false,
        }
    }

    fn changes_audio(self, clip: &AudioClip) -> bool {
        match self {
            Self::Sound => clip.volume != 1.0 || clip.muted || clip.fade_in > 0.0 || clip.fade_out > 0.0 || clip.duck != Duck::Off,
            Self::Speed => clip.pace != Pace::default(),
            _ => false,
        }
    }

    fn changes_text(self, overlay: &TextOverlay) -> bool {
        let new = TextOverlay::default();
        match self {
            Self::Text => overlay.font_size != new.font_size || overlay.bold != new.bold || overlay.font != new.font || overlay.align != new.align,
            Self::Style => overlay.color != new.color || overlay.outline != new.outline || overlay.outline_width != new.outline_width || overlay.shadow != new.shadow || overlay.bg_color != new.bg_color || overlay.opacity != new.opacity,
            Self::Position => overlay.x != new.x || overlay.y != new.y,
            Self::Motion => overlay.motion_in != TextMotion::None || overlay.motion_out != TextMotion::None,
            _ => false,
        }
    }
}

/// The sections of the selected clip, in the order its inspector lists them.
pub(super) fn sections(doc: &Doc, sel: Selection) -> Vec<Section> {
    match sel {
        Selection::Video(id) => {
            let photo = doc.video_clips().find(|c| c.id == id).is_some_and(|c| c.is_photo);
            let all = [Section::Transform, Section::Crop, Section::Graph, Section::Composite, Section::Picture, Section::Speed, Section::Color, Section::Effects, Section::Transitions, Section::Captions, Section::Sound];
            all.into_iter().filter(|s| !photo || !matches!(s, Section::Speed | Section::Sound)).collect()
        }
        Selection::Audio(_) => vec![Section::Sound, Section::Speed, Section::Beats, Section::Captions],
        Selection::Text(_) => vec![Section::Text, Section::Style, Section::Position, Section::Motion],
    }
}

/// The sections a page's inspector tab shows, in order.
pub(super) fn tab_sections(tab: InspectorTab) -> &'static [Section] {
    match tab {
        InspectorTab::Layer => &[Section::Transform, Section::Composite],
        InspectorTab::Speed => &[Section::Speed],
        InspectorTab::Sound => &[Section::Sound],
        InspectorTab::Color => &[Section::Color],
        InspectorTab::Effects => &[Section::Effects, Section::Transitions],
        InspectorTab::Graph => &[Section::Graph],
        InspectorTab::Focus => &[Section::Crop, Section::Picture],
        InspectorTab::Text => &[],
    }
}

/// What a clip's rows read besides the clip, and what they ask for beyond editing it,
/// which `apply` carries out once they are drawn.
pub(super) struct Wants {
    page: Page,
    playhead: Ticks,
    near: f64,
    angles: Vec<String>,
    filters: Vec<PathBuf>,
    board: bool,
    beats_found: usize,
    met_on_left: bool,
    captioning: bool,
    normalizing: bool,
    clip_loudness: f32,
    sound_on: Option<String>,
    locked: bool,
    dirty: bool,
    detach: bool,
    lut: bool,
    freeze: bool,
    angle: Option<usize>,
    pace: Option<Pace>,
    mask_shown: Option<(u64, usize)>,
    grade_node: usize,
    matte_shown: Option<u64>,
    track: Option<usize>,
    cutout_model: bool,
    graph_media: bool,
    auto: bool,
    measure: bool,
    mending: bool,
    spot_heal: bool,
    spot_radius: f32,
    aces: bool,
    filter: Option<(PathBuf, String, Option<usize>)>,
    jump: Option<Ticks>,
    beats: Option<PathBuf>,
    captions: bool,
    select_sound: bool,
    normalize: bool,
}

impl Wants {
    pub fn new(s: &mut State, sel: Selection) -> Self {
        let page = s.page;
        let board = !(page == Page::Fx && s.suite.board_open);
        let filters = match sel {
            Selection::Video(_) => s.suite.installed_filters.get_or_insert_with(|| installed_filters(&filter_folders())).clone(),
            Selection::Audio(_) | Selection::Text(_) => Vec::new(),
        };
        let suite = &s.suite;
        let proj = suite.project();
        let doc = &proj.doc;
        let (angles, beats_found) = match sel {
            Selection::Video(id) => (proj.angles(id), 0),
            Selection::Audio(id) => (Vec::new(), doc.audio_clips().find(|c| c.id == id).and_then(|c| doc.media.iter().find(|m| m.path == c.path)).map_or(0, |m| m.beats.len())),
            Selection::Text(_) => (Vec::new(), 0),
        };
        Self {
            page,
            playhead: proj.playhead,
            near: f64::from(secs(doc.rate.frame())) / 2.0,
            angles,
            filters,
            board,
            beats_found,
            met_on_left: match sel {
                Selection::Video(id) => met_on_left(doc, id),
                Selection::Audio(_) | Selection::Text(_) => false,
            },
            captioning: suite.captioning,
            normalizing: suite.normalizing.is_some(),
            clip_loudness: suite.clip_loudness,
            sound_on: match sel {
                Selection::Video(id) => doc.separated_sound(id).first().and_then(|sound| doc.track_of(*sound)).map(|t| t.name()),
                Selection::Audio(_) | Selection::Text(_) => None,
            },
            locked: doc.locked(sel),
            dirty: false,
            detach: false,
            lut: false,
            freeze: false,
            angle: None,
            pace: None,
            mask_shown: suite.mask_shown,
            grade_node: suite.grade_node,
            matte_shown: suite.matte_shown,
            track: None,
            cutout_model: false,
            graph_media: false,
            auto: false,
            measure: false,
            mending: suite.mending,
            spot_heal: suite.spot_heal,
            spot_radius: suite.spot_radius,
            aces: doc.aces,
            filter: None,
            jump: None,
            beats: None,
            captions: false,
            select_sound: false,
            normalize: false,
        }
    }
}

/// Carries out what the rows of `sel`'s sections asked for.
pub(super) fn apply(s: &mut State, sel: Selection, w: Wants) {
    let id = sel.id();
    let mut dirty = w.dirty;
    if let Some(t) = w.jump {
        s.suite.project_mut().set_playhead(t);
        dirty = true;
    }
    if dirty {
        s.suite.mark_dirty();
    }
    if w.lut {
        s.actions.push(Action::PickLut(id));
    }
    if w.aces != s.suite.project().doc.aces {
        s.suite.project_mut().doc.aces = w.aces;
        s.suite.mark_dirty();
    }
    if w.graph_media {
        s.actions.push(Action::AddGraphMedia(id));
    }
    (s.suite.mending, s.suite.spot_heal, s.suite.spot_radius) = (w.mending, w.spot_heal, w.spot_radius);
    if w.auto {
        let shown = s.suite.shown.take();
        if let (Some(picture), Some(clip)) = (&shown, s.suite.project_mut().doc.video_clip_mut(id)) {
            clip.grade = auto_grade(&picture.2, clip.grade);
            s.suite.mark_dirty();
        }
        s.suite.shown = shown;
    }
    if w.cutout_model {
        s.actions.push(Action::GetCutoutModel);
    }
    if w.measure {
        s.actions.push(Action::MeasureFootage(id));
    }
    if let Some(node) = w.track {
        s.actions.push(Action::TrackWindow(id, node));
    }
    if let Some((path, effect, replace)) = w.filter {
        s.actions.push(Action::AddFilter(FilterAsk { clip: id, path, id: effect, replace }));
    }
    if let Some(pace) = w.pace {
        s.suite.set_pace(sel, pace);
    }
    s.suite.grade_node = w.grade_node;
    if w.matte_shown != s.suite.matte_shown {
        s.suite.matte_shown = w.matte_shown;
        s.suite.mark_dirty();
    }
    if w.mask_shown != s.suite.mask_shown {
        s.suite.mask_shown = w.mask_shown;
        s.suite.mark_dirty();
    }
    if let Some(angle) = w.angle
        && !s.suite.switch_angle(angle)
    {
        s.say("Move the playhead onto the multicam clip to cut there", true);
    }
    if w.freeze && !s.suite.freeze_frame() {
        s.say("Move the playhead onto the video clip to hold a frame of it", true);
    }
    if w.detach && s.suite.detach_audio() {
        s.say("Its sound is on an audio track of its own", false);
    }
    if let Some(path) = w.beats {
        s.actions.push(Action::FindBeats(path));
        s.say("Listening for the beat…", false);
    }
    if w.captions {
        s.actions.push(Action::MakeCaptions(Some(sel)));
    }
    s.suite.clip_loudness = w.clip_loudness;
    if w.normalize {
        s.actions.push(Action::NormalizeClip(sel));
    }
    if w.select_sound {
        let sound = s.suite.project().doc.separated_sound(id);
        if !sound.is_empty() {
            s.suite.project_mut().selection = sound;
        }
    }
}

const QUERY: &str = "insp-query";
pub(super) const FIND: &str = "insp-find";

fn query_of(ui: &Ui) -> String {
    ui.data(|d| d.get_temp::<String>(Id::unique(QUERY))).unwrap_or_default()
}

fn set_query(ui: &Ui, query: &str) {
    ui.data_mut(|d| {
        if query.is_empty() {
            d.remove::<String>(Id::unique(QUERY));
        } else {
            d.insert_temp(Id::unique(QUERY), query.to_owned());
        }
    });
}

/// Whether a row called `label` shows under what Studio's inspector is searched for.
pub(super) fn found(ui: &Ui, label: &str) -> bool {
    found_any(ui, &[label])
}

/// Whether a block of rows called `labels` shows under what Studio's inspector is
/// searched for: it does when any of them holds it.
pub(super) fn found_any(ui: &Ui, labels: &[&str]) -> bool {
    let query = query_of(ui);
    query.is_empty() || labels.iter().any(|label| label.to_lowercase().contains(&query))
}

/// Whether `section` shows while Studio's inspector is searched for `query`: its title
/// or one of its rows holds it, in any case.
pub(super) fn section_matches(section: Section, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty() || section.title().to_lowercase().contains(&query) || section.keywords().iter().any(|k| k.to_lowercase().contains(&query))
}

/// The section Studio's inspector goes to for a page's inspector tab.
fn tab_section(tab: InspectorTab) -> Option<Section> {
    match tab {
        InspectorTab::Text => Some(Section::Text),
        tab => tab_sections(tab).first().copied(),
    }
}

/// A row with one button: in Studio as wide as its label and 24 tall, a bare Ghost one
/// with its label flush with the row labels; on the other pages across the row and
/// `wall_h` tall. Whether it was clicked; the search can leave it out.
pub(super) fn button_row(ui: &mut Ui, salt: impl Salt, glyph: &str, label: &str, kind: Kind, wall_h: f32, hint: &str) -> bool {
    if !found(ui, label) {
        return false;
    }
    let studio = skin(ui) == Skin::Studio;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), if studio { 32.0 } else { wall_h }), Sense::hover());
    let flush = if kind == Kind::Ghost && glyph.is_empty() { studio::PAD } else { 0.0 };
    let r = if studio { Rect::from_min_size(row.min + vec2(-flush, 4.0), vec2(button_w(ui, glyph, label, false).min(row.width() + flush), studio::CONTROL_H)) } else { row };
    let resp = button(ui, r, salt, glyph, label, false, kind);
    if hint.is_empty() { resp.clicked() } else { resp.on_hover_text(hint).clicked() }
}

/// A line saying why a section has no controls, left out while searching.
fn note_row(ui: &mut Ui, text: &str) {
    note_row_in(ui, text, studio::DIM, DIM);
}

fn faint_note_row(ui: &mut Ui, text: &str) {
    note_row_in(ui, text, studio::FAINT, FAINT);
}

fn note_row_in(ui: &mut Ui, text: &str, studio_ink: Color32, wall_ink: Color32) {
    if !query_of(ui).is_empty() {
        return;
    }
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    ui.painter().text(row.left_center(), Align2::LEFT_CENTER, text, f(12.0), if skin(ui) == Skin::Studio { studio_ink } else { wall_ink });
}

fn lut_row(ui: &mut Ui, clip: &mut VideoClip, name: Option<&str>, w: &mut Wants) {
    let studio = skin(ui) == Skin::Studio;
    let label = "Look-up table";
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), if studio { 29.0 } else { 32.0 }), Sense::hover());
    let (from, top, bottom) = if studio { (row.left() + (text_w(ui, label, f(12.0)) + 12.0).max(66.0), row.top(), row.top() + studio::CONTROL_H) } else { (row.right() - 170.0, row.top() + 1.0, row.bottom() - 1.0) };
    ui.painter().text(pos2(row.left(), (top + bottom) / 2.0 - if studio { 1.0 } else { 0.0 }), Align2::LEFT_CENTER, label, f(12.0), if studio { studio::DIM } else { DIM });
    let off_w = if studio { studio::CONTROL_H } else { 28.0 };
    let pick_r = Rect::from_min_max(pos2(from, top), pos2(row.right() - if name.is_some() { off_w + 4.0 } else { 0.0 }, bottom));
    let font = if studio { f(12.5) } else { f(13.5) };
    if button(ui, pick_r, "cc-lut", "", &elide(ui, name.unwrap_or("Load a table"), font, pick_r.width() - 24.0), false, Kind::Plain).on_hover_text("A .cube (3D or 1D), .3dl, .csp, .spi3d or .spi1d table, as Resolve, Nuke and most colour tools write").clicked() {
        w.lut = true;
    }
    if name.is_some() && icon_button(ui, Rect::from_min_max(pos2(row.right() - off_w, top), pos2(row.right(), if studio { bottom } else { row.bottom() })), "cc-lut-off", ico::CLOSE).on_hover_text("Remove the table").clicked() {
        clip.lut = None;
        w.dirty = true;
    }
}

/// The selected clip, to draw its sections' rows.
enum Chosen<'a> {
    Video(&'a mut VideoClip),
    Audio(&'a mut AudioClip),
    Text(&'a mut TextClip),
}

impl Chosen<'_> {
    fn rows(&mut self, ui: &mut Ui, section: Section, w: &mut Wants) {
        match self {
            Self::Video(clip) => video_section(ui, section, clip, w),
            Self::Audio(clip) => audio_section(ui, section, clip, w),
            Self::Text(clip) => text_section(ui, section, clip, w),
        }
    }
}

/// Studio's inspector: the rail of the chosen clip's sections, and in `body` while it is
/// open the clip's name, track, In and length, Find a control, and every section in one
/// scrolling list, or the scopes while they are open.
pub(super) fn studio_inspector(ui: &mut Ui, body: Option<Rect>, rail: Rect, s: &mut State) {
    bridge_tab(s);
    let sel = s.suite.project().selected();
    let doc = &s.suite.project().doc;
    let listed = sel.map_or_else(Vec::new, |sel| sections(doc, sel));
    let changed: Vec<bool> = sel.map_or_else(Vec::new, |sel| listed.iter().map(|x| x.changed(doc, sel)).collect());
    inspector_rail(ui, rail, s, &listed, &changed);
    let Some(body) = body else { return };
    if s.suite.scopes_open {
        return scopes_panel(ui, body, s, true);
    }
    ui.painter().rect_filled(body, 0.0, studio::PANEL);
    let Some(sel) = sel else {
        let p = ui.painter();
        let text = p.layout("Select a clip on the timeline to adjust it".to_owned(), f(12.5), studio::FAINT, body.width() - 40.0);
        p.galley(body.center() - text.size() / 2.0, text, studio::FAINT);
        return;
    };
    let mut wants = Wants::new(s, sel);
    let top = clip_header(ui, body, s, sel, &mut wants);
    let find_r = Rect::from_x_y_ranges(body.left() + 10.0..=body.right() - 17.0, top + 53.0..=top + 77.0);
    let key = s.keys.chords(Command::FindControl).first().map(|c| if c.ctrl || c.shift || c.alt { c.text() } else { c.key.symbol_or_name().to_owned() });
    let find = studio::field(ui, find_r, FIND, &mut s.suite.inspector_find, "Find a control", "Find a control", key.as_deref(), Some("Clear the search"));
    if (find.has_focus() || find.lost_focus()) && ui.input(|i| i.key_pressed(Key::Escape)) {
        s.suite.inspector_find.clear();
    }
    studio::hline(ui.painter(), Rangef::new(body.left() - 1.0, body.right() - 10.0), top + 85.0, studio::RULE);
    let list = Rect::from_x_y_ranges(body.x_range(), top + 86.0..=body.bottom());
    if list.height() > 1.0 {
        section_list(ui, list, s, sel, &listed, &mut wants);
    }
    apply(s, sel, wants);
}

/// When a page's inspector tab changes, Studio's inspector goes to its section.
fn bridge_tab(s: &mut State) {
    let proj = s.suite.project_mut();
    let tab = proj.inspector_tab;
    if proj.inspector_bridged == tab {
        return;
    }
    proj.inspector_bridged = tab;
    if let Some(section) = tab_section(tab) {
        s.suite.inspector_jump = Some(section);
        s.suite.inspector_folded.remove(&section);
    }
}

/// The rail beside the inspector: a cell per section that goes to it, teal at the one
/// shown and dotted where the clip was changed; the scopes; and the keys that go there.
fn inspector_rail(ui: &Ui, rail: Rect, s: &mut State, listed: &[Section], changed: &[bool]) {
    let n = listed.len() as f32;
    let roomy = 28.0 * n + 72.0 <= rail.height();
    let scopes_y = rail.bottom() - if roomy { 52.0 } else { 20.0 };
    let pitch = if n > 1.0 { ((scopes_y - 28.0 - rail.top() - 20.0) / (n - 1.0)).clamp(18.0, 28.0) } else { 28.0 };
    let shown = s.suite.inspector_panel_open && !s.suite.scopes_open;
    for (i, (section, changed)) in listed.iter().zip(changed).enumerate() {
        let cell = Rect::from_center_size(pos2(rail.center().x, rail.top() + 20.0 + pitch * i as f32), vec2(rail.width(), pitch));
        let title = section.title();
        let hint = if *changed { format!("{title} · changed") } else { title.to_owned() };
        let on = shown && s.suite.inspector_active == Some(*section);
        if studio::rail_item(ui, cell, ("insp-rail", i), section.glyph(), on, *changed, &format!("Go to {title}")).on_hover_text(hint).clicked() {
            s.suite.inspector_jump = Some(*section);
            s.suite.inspector_folded.remove(section);
            s.suite.inspector_panel_open = true;
            s.suite.scopes_open = false;
        }
    }
    let scopes = Rect::from_center_size(pos2(rail.center().x, scopes_y), vec2(rail.width(), 28.0));
    if studio::rail_item(ui, scopes, "insp-rail-scopes", ico::SCOPES, s.suite.scopes_open, false, "Scopes").on_hover_text("Scopes").clicked() {
        s.suite.scopes_open = !s.suite.scopes_open;
    }
    if roomy {
        let p = ui.painter();
        p.text(pos2(rail.center().x, rail.bottom() - 24.0), Align2::CENTER_CENTER, "Alt", f(9.0), studio::FAINT);
        p.text(pos2(rail.center().x, rail.bottom() - 11.0), Align2::CENTER_CENTER, "1\u{2013}9", f(9.0), studio::FAINT);
    }
}

/// The chosen clip's kind and name, then its track, In and length, then a multicam
/// clip's angles. Returns where the rows under them are measured from.
fn clip_header(ui: &Ui, body: Rect, s: &State, sel: Selection, w: &mut Wants) -> f32 {
    let doc = &s.suite.project().doc;
    let x = body.left() + 10.0;
    let (glyph, name) = match sel {
        Selection::Video(id) => doc.video_clips().find(|c| c.id == id).map_or((ico::FILM, String::new()), |c| (if c.is_photo { ico::CAMERA } else { ico::FILM }, c.name.clone())),
        Selection::Audio(id) => (ico::MUSIC, doc.audio_clips().find(|c| c.id == id).map_or_else(String::new, |c| c.name.clone())),
        Selection::Text(id) => (ico::TEXT, doc.text_clips().find(|c| c.id == id).and_then(|c| c.overlay.text.lines().next().map(str::to_owned)).unwrap_or_default()),
    };
    let p = ui.painter();
    let row = body.top() + 18.0;
    p.text(pos2(x + 1.0, row), Align2::LEFT_CENTER, glyph, icon(13.0), studio::TEXT);
    p.text(pos2(x + 21.0, row - 1.0), Align2::LEFT_CENTER, elide(ui, &name, sb(13.5), body.right() - 18.0 - x - 21.0), sb(13.5), studio::TEXT_HI);
    let track = doc.track_of(sel).map_or_else(String::new, |t| t.name());
    let (source, len) = doc.span_of(sel).map_or((0, 0), |span| (span.source, span.len));
    let mut at = x;
    for (text, font, gap) in [(track, mono(11.0), 8.0), ("In".to_owned(), f(11.5), 6.0), (timecode(source, doc.rate), mono(11.0), 8.0), ("Length".to_owned(), f(11.5), 6.0), (timecode(len, doc.rate), mono(11.0), 0.0)] {
        if !text.is_empty() {
            at = p.text(pos2(at, body.top() + 38.0), Align2::LEFT_CENTER, text, font, studio::DIM).right() + gap;
        }
    }
    let angle = match sel {
        Selection::Video(id) => doc.video_clips().find(|c| c.id == id).and_then(|c| c.angle).filter(|_| !w.angles.is_empty()),
        _ => None,
    };
    let Some(shown) = angle else { return body.top() };
    let name = format!("\u{b7} Angle {shown}: {}", w.angles.get(shown - 1).map_or("", String::as_str));
    p.text(pos2(at + 8.0, body.top() + 38.0), Align2::LEFT_CENTER, elide(ui, &name, f(11.5), body.right() - 18.0 - at - 8.0), f(11.5), studio::DIM);
    let numbers: Vec<String> = (1..=w.angles.len()).map(|n| n.to_string()).collect();
    let options: Vec<&str> = numbers.iter().map(String::as_str).collect();
    let r = Rect::from_x_y_ranges(x..=body.right() - 17.0, body.top() + 51.0..=body.top() + 51.0 + studio::CONTROL_H);
    if let Some(pick) = segmented(ui, r, "v-angle", &options, shown - 1) {
        w.angle = Some(pick + 1);
    }
    body.top() + 30.0
}

/// Every shown section of the chosen clip in one scrolling list in `list`: its head,
/// then its rows unless folded. What it is searched for picks the sections and rows; it
/// scrolls to the section asked for, and marks the one at its top as shown.
fn section_list(ui: &mut Ui, list: Rect, s: &mut State, sel: Selection, listed: &[Section], wants: &mut Wants) {
    let query = s.suite.inspector_find.trim().to_lowercase();
    let shown: Vec<Section> = listed.iter().copied().filter(|x| section_matches(*x, &query)).collect();
    let jump = s.suite.inspector_jump.take();
    let mut folded = std::mem::take(&mut s.suite.inspector_folded);
    if let Some(section) = jump {
        folded.remove(&section);
    }
    let doc = &mut s.suite.project_mut().doc;
    let chosen = match sel {
        Selection::Video(id) => doc.video_clip_mut(id).map(Chosen::Video),
        Selection::Audio(id) => doc.audio_clip_mut(id).map(Chosen::Audio),
        Selection::Text(id) => doc.text_clip_mut(id).map(Chosen::Text),
    };
    let Some(mut chosen) = chosen else {
        s.suite.inspector_folded = folded;
        return;
    };
    let rule = Rangef::new(list.left(), list.right() - 10.0);
    let mut heads: Vec<(Section, Rect)> = Vec::new();
    let mut child = ui.new_child(UiBuilder::new().max_rect(list));
    studio::scroll_style(&mut child);
    child.spacing_mut().item_spacing.y = 0.0;
    let output = ScrollArea::vertical().id_salt("studio-insp-scroll").auto_shrink(false).show(&mut child, |ui| {
        Frame::NONE.inner_margin(Margin { left: 10, right: 0, top: 0, bottom: 0 }).show(ui, |ui| {
            ui.set_width((list.width() - 28.0).max(120.0));
            set_query(ui, &query);
            let searching = !query.is_empty();
            for section in &shown {
                let title = section.title();
                let (head, open) = studio::section(ui, ("insp-section", *section), title, &format!("{title} section"), searching || !folded.contains(section), rule);
                if head.clicked() && !searching && !folded.remove(section) {
                    folded.insert(*section);
                }
                if jump == Some(*section) {
                    ui.scroll_to_rect_animation(head.rect, Some(Align::TOP), style::ScrollAnimation::none());
                }
                heads.push((*section, head.rect));
                if !searching && !open {
                    continue;
                }
                let whole = searching && title.to_lowercase().contains(&query);
                if whole {
                    set_query(ui, "");
                }
                let height_id = Id::unique(("insp-height", *section));
                let (at, view) = (ui.cursor().top(), ui.clip_rect());
                let seen = ui.data(|d| d.get_temp::<f32>(height_id)).is_none_or(|h| at < view.bottom() && at + h > view.top());
                let drawn = ui.scope_builder(if seen { UiBuilder::new() } else { UiBuilder::new().invisible() }, |ui| {
                    chosen.rows(ui, *section, wants);
                    ui.add_space(15.0);
                });
                ui.data_mut(|d| d.insert_temp(height_id, drawn.response.rect.height()));
                if whole {
                    set_query(ui, &query);
                }
            }
            if shown.is_empty() {
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
                ui.painter().text(row.left_center(), Align2::LEFT_CENTER, "Nothing called that here", f(12.5), studio::FAINT);
            }
            set_query(ui, "");
        });
    });
    s.suite.inspector_folded = folded;

    let view = output.inner_rect;
    let pin_id = Id::unique("insp-pinned");
    let scrolled = ui.input(|i| i.pointer.hover_pos().is_some_and(|at| list.contains(at) && (i.smooth_scroll_delta.y != 0.0 || i.pointer.primary_down() && at.x > view.right())));
    let pinned = match jump {
        Some(section) => Some(section),
        None if scrolled => None,
        None => ui.data(|d| d.get_temp::<Section>(pin_id)),
    }
    .filter(|p| heads.iter().any(|(x, _)| x == p));
    ui.data_mut(|d| match pinned {
        Some(section) => drop(d.insert_temp(pin_id, section)),
        None => d.remove::<Section>(pin_id),
    });
    let spied = heads.iter().rev().find(|(_, r)| r.top() <= view.top() + 8.0).or(heads.first()).map(|(x, _)| *x);
    s.suite.inspector_active = pinned.or(spied);
    if let Some(tab) = s.suite.inspector_active.map(Section::tab) {
        let proj = s.suite.project_mut();
        (proj.inspector_tab, proj.inspector_bridged) = (tab, tab);
    }
}

/// A multicam clip's angle switch, above its sections.
pub(super) fn angle_rows(ui: &mut Ui, clip: &VideoClip, w: &mut Wants) {
    let Some(shown) = clip.angle.filter(|_| !w.angles.is_empty()) else { return };
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    let name = w.angles.get(shown - 1).map_or("", String::as_str);
    ui.painter().text(row.left_center(), Align2::LEFT_CENTER, format!("Angle {shown}: {name}"), f(12.0), DIM);
    let numbers: Vec<String> = (1..=w.angles.len()).map(|n| n.to_string()).collect();
    let options: Vec<&str> = numbers.iter().map(String::as_str).collect();
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    if let Some(pick) = segmented(ui, row, "v-angle", &options, shown - 1) {
        w.angle = Some(pick + 1);
    }
    ui.add_space(6.0);
}

pub(super) fn video_section(ui: &mut Ui, section: Section, clip: &mut VideoClip, w: &mut Wants) {
    match section {
        Section::Transform => transform_rows(ui, clip, w),
        Section::Crop => crop_rows(ui, clip, w),
        Section::Graph => video_graph_rows(ui, clip, w),
        Section::Composite => composite_rows(ui, clip, w),
        Section::Picture => picture_rows(ui, clip, w),
        Section::Speed => video_speed_rows(ui, clip, w),
        Section::Color => color_rows(ui, clip, w),
        Section::Effects => video_effects_rows(ui, clip, w),
        Section::Transitions => transitions_rows(ui, clip, w),
        Section::Captions => captions_rows(ui, !clip.is_photo && clip.audio_linked && !clip.muted, w),
        Section::Sound => video_sound_rows(ui, clip, w),
        Section::Beats | Section::Text | Section::Style | Section::Position | Section::Motion => {}
    }
}

pub(super) fn audio_section(ui: &mut Ui, section: Section, clip: &mut AudioClip, w: &mut Wants) {
    match section {
        Section::Sound => audio_sound_rows(ui, clip, w),
        Section::Speed => w.pace = pace_rows(ui, "a-pace", clip.pace),
        Section::Beats => beats_rows(ui, clip, w),
        Section::Captions => captions_rows(ui, !clip.muted, w),
        _ => {}
    }
}

pub(super) fn text_section(ui: &mut Ui, section: Section, clip: &mut TextClip, w: &mut Wants) {
    match section {
        Section::Text => text_rows(ui, clip, w),
        Section::Style => style_rows(ui, &mut clip.overlay, w),
        Section::Position => position_rows(ui, &mut clip.overlay, w),
        Section::Motion => motion_rows(ui, &mut clip.overlay, w),
        _ => {}
    }
}

fn percent(v: f32) -> String {
    format!("{:.0}%", v * 100.0)
}

fn transform_rows(ui: &mut Ui, clip: &mut VideoClip, w: &mut Wants) {
    let playhead = w.playhead;
    let source = clip.source_at(playhead);
    let on_key = clip.key_at(source);
    if found_any(ui, &["Add keyframe", "Remove keyframe", "Next keyframe", "Keyframe before"]) {
        let studio = skin(ui) == Skin::Studio;
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), if studio { 36.0 } else { 32.0 }), Sense::hover());
        let mut keys_row = Row(if studio { Rect::from_min_size(row.min + vec2(0.0, 4.0), vec2(row.width(), studio::CONTROL_H)) } else { row });
        let label = if on_key.is_some() { "Remove keyframe" } else { "Add keyframe" };
        if button(ui, keys_row.left(button_w(ui, "", label, false)), "ly-key", "", label, false, Kind::Plain).on_hover_text("Keyframes animate the layer: set it differently at two times and it moves between them").clicked() {
            if on_key.is_some() {
                clip.remove_key(source);
            } else {
                clip.add_key(source);
            }
            w.dirty = true;
        }
        let to_timeline = |at: Ticks| clip.timeline_start + at - clip.source_start;
        let next = clip.keys.iter().map(|k| to_timeline(k.at)).find(|t| *t > playhead);
        let before = clip.keys.iter().map(|k| to_timeline(k.at)).rfind(|t| *t < playhead);
        let cell = if studio { studio::CONTROL_H } else { 30.0 };
        if icon_button(ui, keys_row.right(cell), "ly-next", ico::NEXT).on_hover_text("Next keyframe").clicked() {
            w.jump = next;
        }
        if icon_button(ui, keys_row.right(cell), "ly-before", ico::PREVIOUS).on_hover_text("Keyframe before").clicked() {
            w.jump = before;
        }
    }
    if let Some(i) = clip.key_at(source) {
        let mut smooth = clip.keys[i].ease == Ease::Smooth;
        if toggle_row(ui, "ly-ease", "Ease out of this keyframe", &mut smooth) {
            clip.keys[i].ease = if smooth { Ease::Smooth } else { Ease::Linear };
            w.dirty = true;
        }
    }
    let shown = clip.transform_at(source);
    let place = &mut shown.clone();
    w.dirty |= slider_row(ui, "ly-x", "Position Across", &mut place.x, -0.5, 1.5, |v| format!("{:+.0}%", (v - 0.5) * 100.0));
    w.dirty |= slider_row(ui, "ly-y", "Position Down", &mut place.y, -0.5, 1.5, |v| format!("{:+.0}%", (v - 0.5) * 100.0));
    w.dirty |= slider_row(ui, "ly-scale", "Scale", &mut place.scale, 0.1, 4.0, percent);
    w.dirty |= slider_row(ui, "ly-turn", "Rotation", &mut place.rotation, -180.0, 180.0, |v| format!("{v:+.0}°"));
    w.dirty |= slider_row(ui, "ly-opacity", "Opacity", &mut place.opacity, 0.0, 1.0, percent);
    let at = Blend::ALL.iter().position(|b| *b == place.blend).unwrap_or(0);
    if let Some(pick) = choice_row(ui, "ly-blend", "Blend", &Blend::ALL.map(Blend::name), at) {
        place.blend = Blend::ALL[pick];
        w.dirty = true;
    }
    if *place != shown {
        clip.set_transform_at(source, *place);
    }
    if button_row(ui, "ly-reset", "", "Reset layer", Kind::Ghost, 30.0, "") {
        clip.transform = Transform::default();
        clip.keys.clear();
        w.dirty = true;
    }
}

fn crop_rows(ui: &mut Ui, clip: &mut VideoClip, w: &mut Wants) {
    let signed = |v: f32| format!("{:+.0}", v * 100.0);
    let fixed = &mut clip.correction;
    section_label(ui, "Shape");
    let [mut left, mut top, right, bottom] = fixed.crop;
    let (mut right_in, mut bottom_in) = (1.0 - right, 1.0 - bottom);
    let mut cropped = slider_row(ui, "fo-crop-l", "Crop left", &mut left, 0.0, 0.45, percent);
    cropped |= slider_row(ui, "fo-crop-t", "Crop top", &mut top, 0.0, 0.45, percent);
    cropped |= slider_row(ui, "fo-crop-r", "Crop right", &mut right_in, 0.0, 0.45, percent);
    cropped |= slider_row(ui, "fo-crop-b", "Crop bottom", &mut bottom_in, 0.0, 0.45, percent);
    if cropped {
        fixed.crop = [left, top, 1.0 - right_in, 1.0 - bottom_in];
        w.dirty = true;
    }
    w.dirty |= slider_row(ui, "fo-straighten", "Straighten", &mut fixed.straighten, -45.0, 45.0, |v| format!("{v:+.1}°"));
    w.dirty |= slider_row(ui, "fo-upright", "Upright", &mut fixed.vertical, -1.0, 1.0, signed);
    w.dirty |= slider_row(ui, "fo-level", "Level across", &mut fixed.horizontal, -1.0, 1.0, signed);
    w.dirty |= slider_row(ui, "fo-lens", "Lens", &mut fixed.lens, -1.0, 1.0, signed);
}

fn video_graph_rows(ui: &mut Ui, clip: &mut VideoClip, w: &mut Wants) {
    if !found_any(ui, Section::Graph.keywords()) {
        return;
    }
    let board_h = if skin(ui) == Skin::Studio { 220.0 } else { 260.0 };
    let (edited, media) = graph_rows(ui, clip.id, &mut clip.graph, w.board.then_some(board_h), true);
    w.dirty |= edited;
    w.graph_media |= media;
}

fn composite_rows(ui: &mut Ui, clip: &mut VideoClip, w: &mut Wants) {
    let cut_before = clip.cutout;
    w.dirty |= key_rows(ui, clip, &mut w.matte_shown);
    w.cutout_model |= clip.cutout && !cut_before;
}

fn picture_rows(ui: &mut Ui, clip: &mut VideoClip, w: &mut Wants) {
    let signed = |v: f32| format!("{:+.0}", v * 100.0);
    let fixed = &mut clip.correction;
    section_label(ui, "Light and detail");
    if button_row(ui, "fo-auto", "", "Auto enhance", Kind::Plain, 32.0, "Sets the levels, contrast and white balance from the picture") {
        w.auto = true;
    }
    w.dirty |= slider_row(ui, "fo-clarity", "Clarity", &mut fixed.clarity, -1.0, 1.0, signed);
    w.dirty |= slider_row(ui, "fo-dehaze", "Dehaze", &mut fixed.dehaze, 0.0, 1.0, percent);
    section_label(ui, "Spots");
    toggle_row(ui, "fo-mending", "Mend spots with a click in the viewer", &mut w.mending);
    let ways = ["Heal", "Clone"];
    if let Some(pick) = choice_row(ui, "fo-spot-kind", "Mend by", &ways, if w.spot_heal { 0 } else { 1 }) {
        w.spot_heal = pick == 0;
    }
    slider_row(ui, "fo-spot-size", "Spot size", &mut w.spot_radius, 0.005, 0.15, percent);
    if !fixed.spots.is_empty() {
        let label = format!("Clear {} spot{}", fixed.spots.len(), if fixed.spots.len() == 1 { "" } else { "s" });
        if button_row(ui, "fo-spots-clear", "", &label, Kind::Ghost, 30.0, "") {
            fixed.spots.clear();
            w.dirty = true;
        }
    }
    if fixed.is_neutral() {
        if skin(ui) == Skin::Wall {
            ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
        }
    } else if button_row(ui, "fo-reset", "", "Reset corrections", Kind::Ghost, 30.0, "") {
        *fixed = Default::default();
        w.dirty = true;
    }
    if !clip.is_photo && clip.sequence.is_none() {
        section_label(ui, "Steady and even");
        if clip.footage.is_some() {
            w.dirty |= slider_row(ui, "fo-stabilise", "Stabilise", &mut clip.stabilise, 0.0, 1.0, percent);
            w.dirty |= toggle_row(ui, "fo-deflicker", "Deflicker", &mut clip.deflicker);
        }
        let label = if clip.footage.is_some() { "Measure again" } else { "Measure the clip's motion and light" };
        if button_row(ui, "fo-measure", "", label, if clip.footage.is_some() { Kind::Ghost } else { Kind::Plain }, 32.0, "Reads the clip once to find how its picture shakes and its light flickers") {
            w.measure = true;
        }
    }
    section_label(ui, "Clean-up");
    w.dirty |= slider_row(ui, "fo-sharp", "Sharpen", &mut clip.effects.sharpen, 0.0, 1.0, percent);
    w.dirty |= slider_row(ui, "fo-denoise", "Noise reduction", &mut clip.effects.denoise, 0.0, 1.0, percent);
    if !clip.is_photo {
        w.dirty |= slider_row(ui, "fo-denoise-time", "Noise reduction over time", &mut clip.effects.denoise_time, 0.0, 1.0, percent);
    }
    if w.page != Page::Focus {
        return;
    }
    if !clip.is_photo {
        let at = Retime::ALL.iter().position(|r| *r == clip.retime).unwrap_or(0);
        if let Some(pick) = choice_row(ui, "fo-retime", "Between frames", &Retime::ALL.map(Retime::name), at) {
            clip.retime = Retime::ALL[pick];
            w.dirty = true;
        }
    }
    let cut_before = clip.cutout;
    let mut cut = clip.cutout;
    if toggle_row(ui, "fo-cutout", "Remove the background (keep people)", &mut cut) {
        clip.cutout = cut;
        w.dirty = true;
    }
    w.cutout_model |= clip.cutout && !cut_before;
}

fn video_speed_rows(ui: &mut Ui, clip: &mut VideoClip, w: &mut Wants) {
    if clip.is_photo {
        note_row(ui, "A photo has no speed: trim it to change how long it shows");
        return;
    }
    w.pace = pace_rows(ui, "v-pace", clip.pace);
    let at = Retime::ALL.iter().position(|r| *r == clip.retime).unwrap_or(0);
    if let Some(pick) = choice_row(ui, "v-retime", "Between frames", &Retime::ALL.map(Retime::name), at) {
        clip.retime = Retime::ALL[pick];
        w.dirty = true;
    }
    if button_row(ui, "v-freeze", "", "Hold the frame at the playhead", Kind::Plain, 32.0, "Splits the clip at the playhead and holds that picture for two seconds") {
        w.freeze = true;
    }
}

fn color_rows(ui: &mut Ui, clip: &mut VideoClip, w: &mut Wants) {
    let signed = |v: f32| format!("{:+.0}", v * 100.0);
    toggle_row(ui, "cc-aces", "Grade this sequence in ACES", &mut w.aces);
    let spaces = SourceColour::ALL.map(SourceColour::name);
    let at = SourceColour::ALL.iter().position(|c| *c == clip.source_colour).unwrap_or(0);
    if let Some(pick) = choice_row(ui, "cc-source", "Source colour", &spaces, at) {
        clip.source_colour = SourceColour::ALL[pick];
        w.dirty = true;
    }
    let names: Vec<&str> = FILTERS.iter().map(|f| f.0).chain(["Custom"]).collect();
    let fx = &clip.effects;
    let current = FILTERS.iter().position(|f| f.1 == clip.grade && f.2 == fx.grayscale && f.3 == fx.sepia && f.4 == fx.vignette).unwrap_or(FILTERS.len());
    if let Some(pick) = choice_row(ui, "cc-filter", "Filter", &names, current)
        && let Some((_, grade, grey, sepia, vignette)) = FILTERS.get(pick)
    {
        clip.grade = *grade;
        (clip.effects.grayscale, clip.effects.sepia, clip.effects.vignette) = (*grey, *sepia, *vignette);
        w.dirty = true;
    }
    w.dirty |= slider_row(ui, "cc-bright", "Brightness", &mut clip.grade.brightness, -1.0, 1.0, signed);
    w.dirty |= slider_row(ui, "cc-cont", "Contrast", &mut clip.grade.contrast, -1.0, 1.0, signed);
    w.dirty |= slider_row(ui, "cc-sat", "Saturation", &mut clip.grade.saturation, -1.0, 1.0, signed);
    w.dirty |= slider_row(ui, "cc-temp", "Temperature", &mut clip.grade.temperature, -1.0, 1.0, signed);
    w.dirty |= slider_row(ui, "cc-exp", "Exposure", &mut clip.grade.exposure, -2.0, 2.0, |v| format!("{:+.2} EV", v));
    if button_row(ui, "cc-reset", "", "Reset color", Kind::Ghost, 30.0, "") {
        clip.grade = ColorGrade::default();
        w.dirty = true;
    }
    let name = clip.lut.as_ref().and_then(|file| file.file_name()).map(|n| n.to_string_lossy().into_owned());
    if found_any(ui, &["Look-up table", "Load a table", "Remove the table", name.as_deref().unwrap_or_default()]) {
        lut_row(ui, clip, name.as_deref(), w);
    }
    if name.is_some() {
        w.dirty |= slider_row(ui, "cc-lut-strength", "Table strength", &mut clip.lut_strength, 0.0, 1.0, percent);
    }
    w.dirty |= node_rows(ui, clip, &mut w.grade_node, &mut w.mask_shown, &mut w.track);
}

fn video_effects_rows(ui: &mut Ui, clip: &mut VideoClip, w: &mut Wants) {
    let fx = &mut clip.effects;
    w.dirty |= toggle_row(ui, "fx-gray", "Grayscale (B&W)", &mut fx.grayscale);
    w.dirty |= toggle_row(ui, "fx-sepia", "Sepia", &mut fx.sepia);
    w.dirty |= slider_row(ui, "fx-vig", "Vignette", &mut fx.vignette, 0.0, 1.0, percent);
    w.dirty |= slider_row(ui, "fx-blur", "Blur", &mut fx.blur, 0.0, 10.0, |v| format!("{:.1} px", v));
    let fx_page = w.page == Page::Fx;
    if fx_page {
        w.dirty |= slider_row(ui, "fx-sharp", "Sharpen", &mut fx.sharpen, 0.0, 1.0, percent);
        w.dirty |= slider_row(ui, "fx-denoise", "Noise reduction", &mut fx.denoise, 0.0, 1.0, percent);
        if !clip.is_photo {
            w.dirty |= slider_row(ui, "fx-denoise-time", "Noise reduction over time", &mut fx.denoise_time, 0.0, 1.0, percent);
        }
    }
    if button_row(ui, "fx-reset", "", "Reset effects", Kind::Ghost, 30.0, "") {
        let new = Effects::default();
        if fx_page {
            *fx = new;
        } else {
            (fx.grayscale, fx.sepia, fx.vignette, fx.blur) = (new.grayscale, new.sepia, new.vignette, new.blur);
        }
        w.dirty = true;
    }
    if !found_any(ui, &["Plugin effects", "Add a plugin effect"]) {
        return;
    }
    let source_at = f64::from(secs(clip.source_at(w.playhead)));
    let (edited, add) = filter_rows(ui, &mut clip.filters, &w.filters, source_at, w.near);
    w.dirty |= edited;
    w.filter = add;
}

fn transitions_rows(ui: &mut Ui, clip: &mut VideoClip, w: &mut Wants) {
    let seconds = |v: f32| format!("{v:.2}s");
    if w.met_on_left || clip.transition.is_some() {
        let kinds: Vec<&str> = ["None"].into_iter().chain(TransitionKind::ALL.map(TransitionKind::name)).collect();
        let at = clip.transition.and_then(|t| TransitionKind::ALL.iter().position(|k| *k == t.kind)).map_or(0, |i| i + 1);
        if let Some(pick) = choice_row(ui, "fx-transition", "In", &kinds, at) {
            clip.transition = pick.checked_sub(1).map(|i| Transition { kind: TransitionKind::ALL[i], len: clip.transition.map_or(SECOND / 2, |t| t.len) });
            w.dirty = true;
        }
        if let Some(transition) = &mut clip.transition {
            let mut len = secs(transition.len);
            if slider_row(ui, "fx-transition-len", "Length", &mut len, 0.1, 3.0, seconds) {
                transition.len = ticks(len as f64);
                w.dirty = true;
            }
        }
    } else {
        faint_note_row(ui, "Nothing meets it on the left");
        if query_of(ui).is_empty() {
            ui.add_space(5.0);
        }
    }
    let colours = [None, Some(DipColour::Black), Some(DipColour::White)];
    let at = colours.iter().position(|c| *c == clip.effects.dip.map(|d| d.colour)).unwrap_or(0);
    if let Some(pick) = segmented_row(ui, "fx-dip", "Out", &["None", "Black", "White"], at) {
        clip.effects.dip = colours[pick].map(|colour| Dip { colour, secs: clip.effects.dip.map_or(0.5, |d| d.secs) });
        w.dirty = true;
    }
    if let Some(dip) = &mut clip.effects.dip {
        w.dirty |= slider_row(ui, "fx-dip-len", "Length", &mut dip.secs, 0.1, 3.0, seconds);
    }
    w.dirty |= slider_row(ui, "fx-fi", "Fade in", &mut clip.effects.fade_in, 0.0, 3.0, seconds);
    w.dirty |= slider_row(ui, "fx-fo", "Fade out", &mut clip.effects.fade_out, 0.0, 3.0, seconds);
}

fn met_on_left(doc: &Doc, id: u64) -> bool {
    doc.video.iter().find_map(|t| Some((t, t.get(id)?.timeline_start))).is_some_and(|(track, start)| track.clips.iter().any(|c| c.id != id && (c.timeline_start + c.duration - start).abs() <= ticks(1e-3)))
}

fn segmented_row(ui: &mut Ui, salt: impl Salt, label: &str, options: &[&str], at: usize) -> Option<usize> {
    if !found(ui, label) && !found_any(ui, options) {
        return None;
    }
    if skin(ui) == Skin::Studio {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 29.0), Sense::hover());
        let from = (text_w(ui, label, f(12.0)) + 12.0).max(66.0);
        let cells = Rect::from_min_max(pos2(row.left() + from, row.top()), pos2(row.right() - 5.0, row.top() + studio::CONTROL_H));
        ui.painter().text(pos2(row.left(), cells.center().y - 1.0), Align2::LEFT_CENTER, label, f(12.0), studio::DIM);
        return segmented(ui, cells, salt, options, at);
    }
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    ui.painter().text(row.left_center(), Align2::LEFT_CENTER, label, f(12.0), DIM);
    let wide = options.iter().map(|o| text_w(ui, o, f(13.0)) + 22.0).sum::<f32>() + 6.0;
    segmented(ui, Rect::from_min_max(pos2(row.right() - wide, row.top() + 2.0), pos2(row.right(), row.bottom() - 2.0)), salt, options, at)
}

fn captions_rows(ui: &mut Ui, heard: bool, w: &mut Wants) {
    let kind = if heard && !w.captioning { Kind::Plain } else { Kind::Off };
    if drawn_button_row(ui, "cap-make", ico::TEXT, studio::glyph::text, "Captions from transcript…", kind, "Captions from what is said in this clip, on this PC, on a text track of their own") {
        w.captions = true;
    }
}

fn video_sound_rows(ui: &mut Ui, clip: &mut VideoClip, w: &mut Wants) {
    if clip.is_photo {
        return note_row(ui, "A photo has no sound");
    }
    if !clip.audio_linked {
        let Some(track) = &w.sound_on else { return faint_note_row(ui, "Its sound is on an audio track") };
        faint_note_row(ui, &format!("Its sound is on {track}"));
        if button_row(ui, "v-sound", "", "Select its sound", Kind::Plain, 32.0, "") {
            w.select_sound = true;
        }
        return;
    }
    let kind = if w.locked { Kind::Off } else { Kind::Plain };
    if drawn_button_row(ui, "v-detach", ico::MUSIC, studio::glyph::unlink, "Separate audio", kind, "Puts its sound on an audio track of its own") {
        w.detach = true;
    }
    if skin(ui) == Skin::Studio && found(ui, "Separate audio") {
        ui.add_space(10.0);
    }
    w.dirty |= gain_row(ui, "v-gain", &mut clip.volume);
    w.dirty |= toggle_row(ui, "v-mute", "Mute", &mut clip.muted);
    w.dirty |= sound_fade_rows(ui, "v", &mut clip.sound_fades);
    w.dirty |= duck_row(ui, "v-duck", &mut clip.duck);
    loudness_rows(ui, "v", !clip.muted, w);
}

fn audio_sound_rows(ui: &mut Ui, clip: &mut AudioClip, w: &mut Wants) {
    w.dirty |= gain_row(ui, "a-gain", &mut clip.volume);
    w.dirty |= toggle_row(ui, "a-mute", "Mute", &mut clip.muted);
    let mut fades = [clip.fade_in, clip.fade_out];
    if sound_fade_rows(ui, "a", &mut fades) {
        [clip.fade_in, clip.fade_out] = fades;
        w.dirty = true;
    }
    w.dirty |= duck_row(ui, "a-duck", &mut clip.duck);
    loudness_rows(ui, "a", !clip.muted, w);
}

fn loudness_rows(ui: &mut Ui, salt: &str, heard: bool, w: &mut Wants) {
    let names = LOUDNESS_TARGETS.map(|t| t.0);
    let at = LOUDNESS_TARGETS.iter().position(|t| t.1 == w.clip_loudness).unwrap_or(0);
    if let Some(pick) = choice_row(ui, (salt, "target"), "Target", &names, at) {
        w.clip_loudness = LOUDNESS_TARGETS[pick].1;
    }
    let kind = if heard && !w.normalizing { Kind::Plain } else { Kind::Off };
    if button_row(ui, (salt, "normalize"), "", &format!("Normalize to {}", lufs_text(w.clip_loudness)), kind, 32.0, "Measures the clip's own sound and sets its gain to reach the target") {
        w.normalize = true;
    }
}

const DUCK_LABEL: &str = "Lower under other audio";

fn duck_row(ui: &mut Ui, salt: &str, duck: &mut Duck) -> bool {
    if !found(ui, DUCK_LABEL) {
        return false;
    }
    let names = Duck::ALL.map(Duck::name);
    let at = Duck::ALL.iter().position(|d| d == duck).unwrap_or(0);
    let picked = if skin(ui) == Skin::Studio {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 47.0), Sense::hover());
        studio::choice_wide(ui, row, salt, DUCK_LABEL, &names, at, "Quieter while other clips' sound plays, such as music under a voice")
    } else {
        choice_row(ui, salt, DUCK_LABEL, &names, at)
    };
    let Some(i) = picked.filter(|i| Duck::ALL[*i] != *duck) else { return false };
    *duck = Duck::ALL[i];
    true
}

fn gain_text(volume: f32) -> String {
    if volume > 0.0 { format!("{:.1} dB", 20.0 * volume.log10()) } else { "-\u{221e} dB".to_owned() }
}

fn db_volume(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

fn gain_row(ui: &mut Ui, salt: &str, volume: &mut f32) -> bool {
    let label = "Gain";
    if !found(ui, label) {
        return false;
    }
    let mut db = if *volume > 0.0 { (20.0 * volume.log10()).clamp(GAIN_DB.0, GAIN_DB.1) } else { GAIN_DB.0 };
    let shown = gain_text(*volume);
    let moved = slider_row(ui, salt, label, &mut db, GAIN_DB.0, GAIN_DB.1, |_| shown);
    if ui.ctx().read_response(ui.scope_id().with(salt)).is_some_and(|r| r.double_clicked()) {
        let reset = *volume != 1.0;
        *volume = 1.0;
        return reset;
    }
    if moved {
        *volume = db_volume(db);
    }
    moved
}

fn sound_fade_rows(ui: &mut Ui, salt: &str, fades: &mut [f32; 2]) -> bool {
    let seconds = |v: f32| format!("{v:.2}s");
    let faded_in = slider_row(ui, (salt, "fi"), "Fade in", &mut fades[0], 0.0, 5.0, seconds);
    let faded_out = slider_row(ui, (salt, "fo"), "Fade out", &mut fades[1], 0.0, 5.0, seconds);
    faded_in || faded_out
}

fn drawn_button_row(ui: &mut Ui, salt: impl Salt, glyph: &str, paint: impl FnOnce(&Painter, Pos2, Color32), label: &str, kind: Kind, hint: &str) -> bool {
    if skin(ui) != Skin::Studio {
        return button_row(ui, salt, glyph, label, kind, 32.0, hint);
    }
    if !found(ui, label) {
        return false;
    }
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
    let r = Rect::from_min_size(row.min + vec2(0.0, 7.0), vec2(button_w(ui, glyph, label, false).min(row.width()), studio::CONTROL_H));
    let resp = studio::button_drawn(ui, r, salt, paint, label, kind);
    if hint.is_empty() { resp.clicked() } else { resp.on_hover_text(hint).clicked() }
}

fn beats_rows(ui: &mut Ui, clip: &AudioClip, w: &mut Wants) {
    let label = if w.beats_found > 0 { format!("{} beats marked", w.beats_found) } else { "Find the beats".to_owned() };
    if button_row(ui, "a-beats", "", &label, Kind::Plain, 32.0, "Marks the beats of the song on its clips; moved clips snap to them") {
        w.beats = Some(clip.path.clone());
    }
}

fn text_rows(ui: &mut Ui, clip: &mut TextClip, w: &mut Wants) {
    let overlay = &mut clip.overlay;
    let studio = skin(ui) == Skin::Studio;
    if found(ui, "Text") {
        text_well(ui, clip.id, overlay, studio, w);
    }
    w.dirty |= slider_row(ui, "tx-size", "Font Size", &mut overlay.font_size, 18.0, 160.0, |v| format!("{:.0} px", v));
    w.dirty |= toggle_row(ui, "tx-bold", "Bold", &mut overlay.bold);
    let font_at = FONTS.iter().position(|f| *f == overlay.font).unwrap_or(0);
    if let Some(pick) = choice_row(ui, "tx-font", "Font", &FONTS, font_at) {
        overlay.font = FONTS[pick].to_owned();
        w.dirty = true;
    }
    if !found_any(ui, &["Align", "Left", "Center", "Right"]) {
        return;
    }
    let (ar, _) = ui.allocate_exact_size(vec2(ui.available_width(), if studio { 29.0 } else { 28.0 }), Sense::hover());
    let ar = if studio { Rect::from_min_size(ar.min, vec2(ar.width(), studio::CONTROL_H)) } else { ar };
    let cur_align = match overlay.align {
        TextAlign::Left => 0,
        TextAlign::Center => 1,
        TextAlign::Right => 2,
    };
    if let Some(pick) = segmented(ui, ar, "tx-align", &["Left", "Center", "Right"], cur_align) {
        overlay.align = match pick {
            0 => TextAlign::Left,
            2 => TextAlign::Right,
            _ => TextAlign::Center,
        };
        w.dirty = true;
    }
}

fn text_well(ui: &mut Ui, id: u64, overlay: &mut TextOverlay, studio: bool, w: &mut Wants) {
    let (lbl, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    ui.painter().text(lbl.left_center(), Align2::LEFT_CENTER, "Text", f(12.0), if studio { studio::DIM } else { DIM });
    let (well, _) = ui.allocate_exact_size(vec2(ui.available_width(), 72.0), Sense::hover());
    if studio {
        ui.painter().rect_filled(well, 3.0, studio::WELL);
        outline(ui.painter(), well, 3.0, 1.0, studio::RULE);
    } else {
        card(ui, well, SUNK);
    }
    let edit_rect = well.shrink(6.0);
    let mut te_ui = ui.new_child(UiBuilder::new().max_rect(edit_rect));
    ScrollArea::vertical().id_salt(("tx-edit-scroll", id)).auto_shrink(false).show(&mut te_ui, |ui| {
        let wrap_w = (edit_rect.width() - 14.0).max(80.0);
        ui.set_max_width(wrap_w);
        if ui
            .add(
                TextEdit::multiline(&mut overlay.text)
                    .hint_text("Overlay text")
                    .frame(Frame::NONE)
                    .desired_width(wrap_w)
                    .desired_rows(3)
                    .font(f(13.0))
                    .text_color(if studio { studio::TEXT } else { TEXT }),
            )
            .changed()
        {
            w.dirty = true;
        }
    });
}

fn style_rows(ui: &mut Ui, overlay: &mut TextOverlay, w: &mut Wants) {
    w.dirty |= swatch_row(ui, "tx-sw", "Color", &mut overlay.color);
    let mut outlined = overlay.outline.is_some();
    if toggle_row(ui, "tx-outline", "Outline", &mut outlined) {
        overlay.outline = outlined.then_some([20, 20, 20, 255]);
        w.dirty = true;
    }
    if let Some(color) = &mut overlay.outline {
        w.dirty |= swatch_row(ui, "tx-outline-sw", "Outline Color", color);
        w.dirty |= slider_row(ui, "tx-outline-w", "Outline Width", &mut overlay.outline_width, 1.0, 12.0, |v| format!("{v:.0} px"));
    }
    w.dirty |= toggle_row(ui, "tx-shadow", "Shadow", &mut overlay.shadow);
    let mut has_bg = overlay.bg_color.is_some();
    if toggle_row(ui, "tx-bg", "Background Box", &mut has_bg) {
        overlay.bg_color = if has_bg { Some([0, 0, 0, 150]) } else { None };
        w.dirty = true;
    }
    w.dirty |= slider_row(ui, "tx-op", "Opacity", &mut overlay.opacity, 0.0, 1.0, percent);
}

fn position_rows(ui: &mut Ui, overlay: &mut TextOverlay, w: &mut Wants) {
    w.dirty |= slider_row(ui, "tx-x", "Position X", &mut overlay.x, 0.05, 0.95, percent);
    w.dirty |= slider_row(ui, "tx-y", "Position Y", &mut overlay.y, 0.05, 0.95, percent);
}

fn motion_rows(ui: &mut Ui, overlay: &mut TextOverlay, w: &mut Wants) {
    let motions = TextMotion::ALL.map(TextMotion::name);
    let in_at = TextMotion::ALL.iter().position(|m| *m == overlay.motion_in).unwrap_or(0);
    if let Some(pick) = choice_row(ui, "tx-in", "Comes on", &motions, in_at) {
        overlay.motion_in = TextMotion::ALL[pick];
        w.dirty = true;
    }
    let out_at = TextMotion::ALL.iter().position(|m| *m == overlay.motion_out).unwrap_or(0);
    if let Some(pick) = choice_row(ui, "tx-out", "Goes off", &motions, out_at) {
        overlay.motion_out = TextMotion::ALL[pick];
        w.dirty = true;
    }
    if overlay.motion_in != TextMotion::None || overlay.motion_out != TextMotion::None {
        w.dirty |= slider_row(ui, "tx-motion", "Motion length", &mut overlay.motion_secs, 0.1, 3.0, |v| format!("{v:.1} s"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(id: u64, photo: bool) -> VideoClip {
        VideoClip {
            id,
            asset_id: 1,
            path: PathBuf::from("a.mp4"),
            name: "a.mp4".into(),
            is_photo: photo,
            timeline_start: SECOND * id as Ticks * 10,
            source_start: 0,
            duration: SECOND * 4,
            max_source_duration: SECOND * 60,
            audio_linked: !photo,
            volume: 1.0,
            muted: false,
            grade: ColorGrade::default(),
            effects: Effects::default(),
            sound_fades: [0.0, 0.0],
            duck: Duck::Off,
            transform: Transform::default(),
            keys: Vec::new(),
            transition: None,
            pace: Pace::default(),
            lut: None,
            lut_strength: 1.0,
            sequence: None,
            angle: None,
            tone: Tone::default(),
            nodes: Vec::new(),
            source_colour: SourceColour::default(),
            keyer: None,
            matte: None,
            retime: Retime::default(),
            filters: Vec::new(),
            cutout: false,
            graph: None,
            correction: Default::default(),
            footage: None,
            stabilise: 0.0,
            deflicker: false,
        }
    }

    #[test]
    fn a_section_is_changed_only_by_what_it_holds() {
        let mut doc = Doc::default();
        doc.video[0].clips.push(video(1, false));
        let sel = Selection::Video(1);
        let changed = |doc: &Doc| sections(doc, sel).into_iter().filter(|s| s.changed(doc, sel)).collect::<Vec<_>>();
        assert!(changed(&doc).is_empty());
        doc.video_clip_mut(1).unwrap().grade.saturation = 0.4;
        assert_eq!(changed(&doc), [Section::Color]);
        let clip = doc.video_clip_mut(1).unwrap();
        clip.grade = ColorGrade::default();
        clip.transition = Some(Transition { kind: TransitionKind::ALL[0], len: SECOND });
        assert_eq!(changed(&doc), [Section::Transitions]);
        let clip = doc.video_clip_mut(1).unwrap();
        clip.transition = None;
        clip.effects.dip = Some(Dip { colour: DipColour::Black, secs: 0.5 });
        assert_eq!(changed(&doc), [Section::Transitions]);
        let clip = doc.video_clip_mut(1).unwrap();
        clip.effects.dip = None;
        clip.sound_fades = [0.0, 1.0];
        assert_eq!(changed(&doc), [Section::Sound], "a fade of its sound changes Sound, not Transitions");
        let clip = doc.video_clip_mut(1).unwrap();
        clip.sound_fades = [0.0, 0.0];
        clip.duck = Duck::Light;
        assert_eq!(changed(&doc), [Section::Sound], "so does ducking");
    }

    #[test]
    fn gain_is_shown_in_decibels_and_silence_as_minus_infinity() {
        assert_eq!(gain_text(1.0), "0.0 dB");
        assert_eq!(gain_text(0.0), "-\u{221e} dB");
        assert_eq!(gain_text(db_volume(-6.0)), "-6.0 dB");
        assert_eq!(gain_text(db_volume(GAIN_DB.1)), "12.0 dB");
        assert!((db_volume(-6.0) - 0.501).abs() < 1e-3);
    }

    #[test]
    fn a_clip_is_met_on_the_left_by_one_ending_where_it_starts_on_its_track() {
        let mut doc = Doc::default();
        doc.video[0].clips.push(video(1, false));
        doc.video[0].clips.push(video(2, false));
        assert!(!met_on_left(&doc, 1) && !met_on_left(&doc, 2), "a gap between them");
        doc.video_clip_mut(1).unwrap().duration = SECOND * 10;
        assert!(met_on_left(&doc, 2) && !met_on_left(&doc, 1));
        doc.video_clip_mut(1).unwrap().duration = SECOND * 10 - 3;
        assert!(met_on_left(&doc, 2), "a few ticks short still meets it, as export plays it");
        doc.video.push(doc.video[0].clone());
        doc.video[1].clips.retain(|c| c.id == 1);
        doc.video[1].clips[0].id = 3;
        doc.video[0].clips.retain(|c| c.id == 2);
        assert!(!met_on_left(&doc, 2), "a clip on another track does not meet it");
    }

    #[test]
    fn each_kind_of_clip_has_its_own_sections() {
        let mut doc = Doc::default();
        doc.video[0].clips.push(video(1, false));
        doc.video[0].clips.push(video(2, true));
        assert_eq!(sections(&doc, Selection::Video(1)).len(), 11);
        assert_eq!(sections(&doc, Selection::Video(2)).len(), 9);
        assert!(!sections(&doc, Selection::Video(2)).iter().any(|s| matches!(s, Section::Speed | Section::Sound)));
        assert_eq!(sections(&doc, Selection::Audio(3)), [Section::Sound, Section::Speed, Section::Beats, Section::Captions]);
        assert_eq!(sections(&doc, Selection::Text(4)).len(), 4);
    }

    #[test]
    fn a_row_is_found_in_the_sections_that_draw_it() {
        let mut doc = Doc::default();
        doc.video[0].clips.push(video(1, false));
        let holding = |query: &str| sections(&doc, Selection::Video(1)).into_iter().filter(|s| s.keywords().iter().any(|k| k.to_lowercase().contains(query))).collect::<Vec<_>>();
        assert_eq!(holding("soft edge"), [Section::Composite, Section::Color]);
        assert_eq!(holding("hue width"), [Section::Color]);
        assert_eq!(holding("luma"), [Section::Composite, Section::Color]);
        assert_eq!(holding("make it the output"), [Section::Graph]);
        assert_eq!(holding("fade"), [Section::Transitions, Section::Sound]);
    }

    #[test]
    fn a_section_shows_for_its_title_or_a_row_in_any_case() {
        assert!(section_matches(Section::Color, ""));
        assert!(section_matches(Section::Color, "  "));
        assert!(section_matches(Section::Transitions, "TRANS"));
        assert!(section_matches(Section::Transitions, " Fade "));
        assert!(section_matches(Section::Picture, "noise reduction"));
        assert!(!section_matches(Section::Color, "fade"));
        assert!(!section_matches(Section::Captions, "zzz"));
        assert_eq!(Section::Speed.tab(), InspectorTab::Speed);
        assert_eq!(tab_section(InspectorTab::Layer), Some(Section::Transform));
        assert_eq!(tab_section(InspectorTab::Text), Some(Section::Text));
    }
}
