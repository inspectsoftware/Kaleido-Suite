//! The keyboard shortcuts: what each command is bound to, as shipped or as the user set
//! it, kept in the settings file.
use eframe::egui::{InputState, Key};
use std::collections::HashMap;

const PAGES: [&str; 6] = ["Home", "Media", "Studio", "Spectrum", "FX", "Focus"];
const TOOLS: [&str; 6] = ["Select", "Blade", "Roll", "Slip", "Slide", "Text"];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Command {
    Play,
    Split,
    Delete,
    RippleDelete,
    SelectAll,
    StepBack,
    StepForward,
    PreviousEdit,
    NextEdit,
    Marker,
    ShuttleBack,
    Stop,
    ShuttleForward,
    ZoomIn,
    ZoomOut,
    Undo,
    Redo,
    MarkIn,
    MarkOut,
    Insert,
    Overwrite,
    CloseSource,
    GoToStart,
    GoToEnd,
    Import,
    FindControl,
    Loop,
    Fullscreen,
    Angle(u8),
    Page(u8),
    Tool(u8),
    Section(u8),
}

impl Command {
    pub const ALL: [Command; 58] = [
        Command::Play,
        Command::Split,
        Command::Delete,
        Command::RippleDelete,
        Command::SelectAll,
        Command::StepBack,
        Command::StepForward,
        Command::PreviousEdit,
        Command::NextEdit,
        Command::Marker,
        Command::ShuttleBack,
        Command::Stop,
        Command::ShuttleForward,
        Command::ZoomIn,
        Command::ZoomOut,
        Command::Undo,
        Command::Redo,
        Command::MarkIn,
        Command::MarkOut,
        Command::Insert,
        Command::Overwrite,
        Command::CloseSource,
        Command::GoToStart,
        Command::GoToEnd,
        Command::Import,
        Command::FindControl,
        Command::Loop,
        Command::Fullscreen,
        Command::Angle(1),
        Command::Angle(2),
        Command::Angle(3),
        Command::Angle(4),
        Command::Angle(5),
        Command::Angle(6),
        Command::Angle(7),
        Command::Angle(8),
        Command::Angle(9),
        Command::Page(1),
        Command::Page(2),
        Command::Page(3),
        Command::Page(4),
        Command::Page(5),
        Command::Page(6),
        Command::Tool(1),
        Command::Tool(2),
        Command::Tool(3),
        Command::Tool(4),
        Command::Tool(5),
        Command::Tool(6),
        Command::Section(1),
        Command::Section(2),
        Command::Section(3),
        Command::Section(4),
        Command::Section(5),
        Command::Section(6),
        Command::Section(7),
        Command::Section(8),
        Command::Section(9),
    ];

    pub fn name(self) -> String {
        let name = match self {
            Command::Angle(n) => return format!("Multicam: cut to angle {n}"),
            Command::Page(n) => return format!("Go to the {} page", PAGES.get(usize::from(n).wrapping_sub(1)).unwrap_or(&"")),
            Command::Tool(n) => return format!("Timeline tool: {}", TOOLS.get(usize::from(n).wrapping_sub(1)).unwrap_or(&"")),
            Command::Section(n) => return format!("Inspector: section {n}"),
            Command::Play => "Play and pause",
            Command::Split => "Split at the playhead",
            Command::Delete => "Delete the selected clips",
            Command::RippleDelete => "Ripple delete",
            Command::SelectAll => "Select every clip",
            Command::StepBack => "One frame back",
            Command::StepForward => "One frame on",
            Command::PreviousEdit => "Previous edit or marker",
            Command::NextEdit => "Next edit or marker",
            Command::Marker => "Add or remove a marker",
            Command::ShuttleBack => "Play backwards, faster each time",
            Command::Stop => "Stop",
            Command::ShuttleForward => "Play forwards, faster each time",
            Command::ZoomIn => "Zoom in",
            Command::ZoomOut => "Zoom out",
            Command::Undo => "Undo",
            Command::Redo => "Redo",
            Command::MarkIn => "Mark In",
            Command::MarkOut => "Mark Out",
            Command::Insert => "Source: insert at the playhead",
            Command::Overwrite => "Source: overwrite at the playhead",
            Command::CloseSource => "Source: back to the timeline",
            Command::GoToStart => "Go to the start",
            Command::GoToEnd => "Go to the end",
            Command::Import => "Import media",
            Command::FindControl => "Inspector: find a control",
            Command::Loop => "Loop playback",
            Command::Fullscreen => "Viewer: full screen",
        };
        name.to_owned()
    }

    fn setting(self) -> String {
        match self {
            Command::Angle(n) => format!("key.Angle{n}"),
            Command::Page(n) => format!("key.Page{}", PAGES.get(usize::from(n).wrapping_sub(1)).unwrap_or(&"")),
            Command::Tool(n) => format!("key.Tool{}", TOOLS.get(usize::from(n).wrapping_sub(1)).unwrap_or(&"")),
            Command::Section(n) => format!("key.Section{n}"),
            _ => format!("key.{self:?}"),
        }
    }

    fn defaults(self) -> Vec<Chord> {
        let plain = |key| Chord { ctrl: false, shift: false, alt: false, key };
        let ctrl = |key| Chord { ctrl: true, ..plain(key) };
        let shift = |key| Chord { shift: true, ..plain(key) };
        let alt = |key| Chord { alt: true, ..plain(key) };
        let digits = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
        match self {
            Command::Play => vec![plain(Key::Space)],
            Command::Split => vec![plain(Key::S)],
            Command::Delete => vec![plain(Key::Delete), plain(Key::Backspace)],
            Command::RippleDelete => vec![shift(Key::Delete), shift(Key::Backspace)],
            Command::SelectAll => vec![ctrl(Key::A)],
            Command::StepBack => vec![plain(Key::ArrowLeft)],
            Command::StepForward => vec![plain(Key::ArrowRight)],
            Command::PreviousEdit => vec![plain(Key::ArrowUp)],
            Command::NextEdit => vec![plain(Key::ArrowDown)],
            Command::Marker => vec![plain(Key::M)],
            Command::ShuttleBack => vec![plain(Key::J)],
            Command::Stop => vec![plain(Key::K)],
            Command::ShuttleForward => vec![plain(Key::L)],
            Command::ZoomIn => vec![plain(Key::Equals), plain(Key::Plus), shift(Key::Plus), shift(Key::Equals)],
            Command::ZoomOut => vec![plain(Key::Minus)],
            Command::Undo => vec![ctrl(Key::Z)],
            Command::Redo => vec![Chord { shift: true, ..ctrl(Key::Z) }, ctrl(Key::Y)],
            Command::MarkIn => vec![plain(Key::I)],
            Command::MarkOut => vec![plain(Key::O)],
            Command::Insert => vec![plain(Key::Comma)],
            Command::Overwrite => vec![plain(Key::Period)],
            Command::CloseSource => vec![plain(Key::Escape)],
            Command::GoToStart => vec![plain(Key::Home)],
            Command::GoToEnd => vec![plain(Key::End)],
            Command::Import => vec![ctrl(Key::I)],
            Command::FindControl => vec![plain(Key::Slash), shift(Key::Slash)],
            Command::Loop => vec![ctrl(Key::L)],
            Command::Fullscreen => vec![plain(Key::F)],
            Command::Angle(n) => digits.get(usize::from(n).wrapping_sub(1)).map(|k| plain(*k)).into_iter().collect(),
            Command::Tool(n) => [Key::V, Key::C, Key::N, Key::Y, Key::U, Key::T].get(usize::from(n).wrapping_sub(1)).map(|k| plain(*k)).into_iter().collect(),
            Command::Page(n) => digits[..6].get(usize::from(n).wrapping_sub(1)).map(|k| shift(*k)).into_iter().collect(),
            Command::Section(n) => digits.get(usize::from(n).wrapping_sub(1)).map(|k| alt(*k)).into_iter().collect(),
        }
    }
}

/// A key with the modifiers held with it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Chord {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: Key,
}

impl Chord {
    pub fn text(self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.alt {
            parts.push("Alt");
        }
        parts.push(self.key.name());
        parts.join("+")
    }

    pub fn parse(text: &str) -> Option<Chord> {
        let mut chord = Chord { ctrl: false, shift: false, alt: false, key: Key::Space };
        let mut key = None;
        for part in text.split('+') {
            match part {
                "Ctrl" => chord.ctrl = true,
                "Shift" => chord.shift = true,
                "Alt" => chord.alt = true,
                name => key = Key::from_name(name),
            }
        }
        Some(Chord { key: key?, ..chord })
    }

    /// Whether it was pressed this frame, with exactly its modifiers.
    pub fn pressed(self, input: &InputState) -> bool {
        let held = input.modifiers;
        held.ctrl == self.ctrl && held.shift == self.shift && held.alt == self.alt && input.key_pressed(self.key)
    }
}

/// Every command's chords: as shipped, unless the user bound it otherwise.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keymap {
    changed: HashMap<Command, Vec<Chord>>,
}

impl Keymap {
    /// A command never bound otherwise has its shipped chords, less those the user gave
    /// another command.
    pub fn chords(&self, command: Command) -> Vec<Chord> {
        match self.changed.get(&command) {
            Some(chords) => chords.clone(),
            None => command.defaults().into_iter().filter(|d| !self.changed.iter().any(|(other, chords)| *other != command && chords.contains(d))).collect(),
        }
    }

    pub fn pressed(&self, command: Command, input: &InputState) -> bool {
        self.chords(command).iter().any(|c| c.pressed(input))
    }

    /// Binds `command` to `chord` alone, and takes `chord` from any other command.
    pub fn bind(&mut self, command: Command, chord: Chord) {
        for other in Command::ALL.into_iter().filter(|c| *c != command) {
            let chords = self.chords(other);
            if chords.contains(&chord) {
                self.changed.insert(other, chords.into_iter().filter(|c| *c != chord).collect());
            }
        }
        self.changed.insert(command, vec![chord]);
    }

    pub fn reset(&mut self) {
        self.changed.clear();
    }

    /// The settings file's lines for the commands bound otherwise than shipped.
    pub fn lines(&self) -> String {
        Command::ALL
            .into_iter()
            .filter_map(|c| self.changed.get(&c).map(|chords| format!("{}={}\n", c.setting(), chords.iter().map(|chord| chord.text()).collect::<Vec<_>>().join(" "))))
            .collect()
    }

    /// The keymap the settings file's text describes.
    pub fn read(text: &str) -> Keymap {
        let mut map = Keymap::default();
        for command in Command::ALL {
            let prefix = format!("{}=", command.setting());
            if let Some(value) = text.lines().find_map(|line| line.strip_prefix(&prefix)) {
                map.changed.insert(command, value.split(' ').filter_map(Chord::parse).collect());
            }
        }
        map
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_binding_takes_its_key_from_others_and_is_kept() {
        let mut keys = Keymap::default();
        let ctrl_k = Chord::parse("Ctrl+K").unwrap();
        keys.bind(Command::Split, ctrl_k);
        keys.bind(Command::Marker, Chord::parse("S").unwrap());
        assert_eq!(keys.chords(Command::Split), [ctrl_k]);
        assert_eq!(keys.chords(Command::Marker).iter().map(|c| c.text()).collect::<Vec<_>>(), ["S"]);
        keys.bind(Command::Undo, ctrl_k);
        assert!(keys.chords(Command::Split).is_empty(), "Ctrl+K moved to Undo");
        assert_eq!(keys.chords(Command::Angle(3))[0].text(), "3");
        assert_eq!(keys.chords(Command::Import)[0].text(), "Ctrl+I");
        assert_eq!(keys.chords(Command::Section(9))[0].text(), "Alt+9");
        assert_eq!(keys.chords(Command::FindControl)[0].text(), "Slash");
        assert_eq!(keys.chords(Command::Loop)[0].text(), "Ctrl+L");
        assert_eq!(keys.chords(Command::Fullscreen)[0].text(), "F");
        keys.bind(Command::Angle(3), Chord::parse("F3").unwrap());
        assert!(keys.lines().contains("key.Angle3=F3\n"));

        let back = Keymap::read(&keys.lines());
        assert_eq!(back, keys);
        assert_eq!(Chord::parse("Ctrl+Shift+Z").unwrap().text(), "Ctrl+Shift+Z");
        keys.reset();
        assert_eq!(keys.chords(Command::Split)[0].text(), "S");
    }

    #[test]
    fn a_key_saved_for_another_command_is_not_a_new_command_s_default() {
        let keys = Keymap::read("key.Marker=F\n");
        assert_eq!(keys.chords(Command::Marker)[0].text(), "F");
        assert!(keys.chords(Command::Fullscreen).is_empty(), "F stays with Marker");
        assert_eq!(keys.chords(Command::Loop)[0].text(), "Ctrl+L");
    }
}
