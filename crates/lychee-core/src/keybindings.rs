use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use iced::keyboard::{self, Modifiers};

use crate::Message;
use crate::app::{Command, parse_command};

#[derive(Debug, Clone)]
pub struct Bindings {
    path: Arc<PathBuf>,
    stamp: Option<(Option<SystemTime>, u64)>,
    rejected_stamp: Option<(Option<SystemTime>, u64)>,
    entries: Arc<BTreeMap<u32, BTreeMap<String, Command>>>,
}

impl Hash for Bindings {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.path.hash(state);
        self.entries.hash(state);
    }
}

impl Bindings {
    pub fn from_default_config() -> (Self, Option<String>) {
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
        let path = config_home
            .unwrap_or_else(|| PathBuf::from(".config"))
            .join("lychee/config.toml");
        let mut bindings = Self {
            path: Arc::new(path),
            stamp: None,
            rejected_stamp: None,
            entries: Arc::new(BTreeMap::new()),
        };
        let error = bindings.reload().err();
        (bindings, error)
    }

    pub fn reload(&mut self) -> Result<bool, String> {
        let metadata = match fs::metadata(self.path.as_path()) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let changed = self.stamp.take().is_some();
                let rejected = self.rejected_stamp.take().is_some();
                if !self.entries.is_empty() {
                    self.entries = Arc::new(BTreeMap::new());
                }
                return Ok(changed || rejected);
            }
            Err(error) => return Err(format!("{}: {error}", self.path.display())),
        };
        let stamp = Some((metadata.modified().ok(), metadata.len()));
        if self.stamp == stamp || self.rejected_stamp == stamp {
            return Ok(false);
        }
        let source = fs::read_to_string(self.path.as_path())
            .map_err(|error| format!("{}: {error}", self.path.display()))?;
        let parsed = match Self::parse(&source) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.rejected_stamp = stamp;
                return Err(format!("{}: {error}", self.path.display()));
            }
        };
        self.entries = Arc::new(parsed);
        self.stamp = stamp;
        self.rejected_stamp = None;
        Ok(true)
    }

    fn parse(source: &str) -> Result<BTreeMap<u32, BTreeMap<String, Command>>, String> {
        let config: toml::Table = toml::from_str(source)
            .map_err(|error| format!("Invalid keybinding config: {error}"))?;
        let mut entries = BTreeMap::<u32, BTreeMap<String, Command>>::new();
        if let Some(bindings) = config.get("bindings") {
            let table = bindings
                .as_table()
                .ok_or("[bindings] must be a table".to_owned())?;
            for (key, command) in table {
                let (key, modifiers) = parse_key_chord(key)?;
                let command = command
                    .as_str()
                    .ok_or("Binding commands must be strings".to_owned())?;
                let parsed = parse_command(command)?;
                entries
                    .entry(modifiers.bits())
                    .or_default()
                    .insert(key, parsed);
            }
        }
        Ok(entries)
    }

    pub fn resolve(&self, key: &keyboard::Key, modifiers: Modifiers) -> Option<Message> {
        let key = key_name(key)?;
        let command = self.entries.get(&modifiers.bits())?.get(key.as_ref())?;
        Some(match command {
            Command::Goto(index) => Message::GoTo(*index),
            Command::Next => Message::Next,
            Command::Prev => Message::Prev,
            Command::Reload => Message::Reload,
            Command::Quit => Message::Close,
            Command::Background(value) => Message::RunCommand(format!("background {value}")),
            Command::Overlay => Message::ToggleInfo,
            Command::Fullscreen => Message::ToggleFullscreen,
            Command::ZoomActual => Message::ActualSize,
            Command::ZoomFit => Message::FitWindow,
        })
    }
}

fn key_name(key: &keyboard::Key) -> Option<Cow<'_, str>> {
    match key {
        keyboard::Key::Character(c) => {
            let c = c.as_str();
            if c.bytes().any(|byte| byte.is_ascii_uppercase()) {
                Some(Cow::Owned(c.to_ascii_lowercase()))
            } else {
                Some(Cow::Borrowed(c))
            }
        }
        keyboard::Key::Named(name) => Some(Cow::Borrowed(match name {
            keyboard::key::Named::Space => "space",
            keyboard::key::Named::Escape => "escape",
            keyboard::key::Named::Enter => "enter",
            keyboard::key::Named::ArrowLeft => "arrowleft",
            keyboard::key::Named::ArrowRight => "arrowright",
            keyboard::key::Named::ArrowUp => "arrowup",
            keyboard::key::Named::ArrowDown => "arrowdown",
            keyboard::key::Named::F11 => "f11",
            keyboard::key::Named::Home => "home",
            keyboard::key::Named::End => "end",
            _ => return None,
        })),
        _ => None,
    }
}

fn parse_key_chord(input: &str) -> Result<(String, Modifiers), String> {
    let (modifiers_part, key_part) = if input == "+" {
        ("", "+")
    } else if let Some(prefix) = input.strip_suffix("++") {
        (prefix, "+")
    } else if let Some((prefix, key)) = input.rsplit_once('+') {
        (prefix, key)
    } else {
        ("", input)
    };
    let mut modifiers = Modifiers::NONE;
    for part in modifiers_part.split('+').filter(|part| !part.is_empty()) {
        modifiers |= match part.to_ascii_lowercase().as_str() {
            "shift" => Modifiers::SHIFT,
            "ctrl" | "control" => Modifiers::CTRL,
            "alt" => Modifiers::ALT,
            "super" | "meta" | "logo" => Modifiers::LOGO,
            _ => return Err(format!("Unknown key modifier: {part}")),
        };
    }
    let key = key_part.to_ascii_lowercase();
    if key_part.len() == 1
        && key_part
            .bytes()
            .next()
            .is_some_and(|c| c.is_ascii_uppercase())
    {
        modifiers |= Modifiers::SHIFT;
    }
    if key.is_empty() {
        return Err(format!("Missing key in binding: {input}"));
    }
    let known = key.chars().count() == 1
        || matches!(
            key.as_str(),
            "space"
                | "escape"
                | "enter"
                | "arrowleft"
                | "arrowright"
                | "arrowup"
                | "arrowdown"
                | "f11"
                | "home"
                | "end"
        );
    if !known {
        return Err(format!("Unknown key in binding: {input}"));
    }
    Ok((key, modifiers))
}

/// Default bindings. `empty_mods` means no Ctrl, Alt, or Super; Shift is
/// deliberately allowed so shifted keys can be matched independently.
pub fn handle_key_event(
    key: &keyboard::Key,
    ctrl: bool,
    shift: bool,
    empty_mods: bool,
) -> Option<Message> {
    if ctrl || !empty_mods {
        return None;
    }
    if shift {
        if let keyboard::Key::Character(c) = key {
            match c.as_str() {
                "R" => return Some(Message::RotateCCW),
                "F" => return Some(Message::FlipVertical),
                "G" => return Some(Message::GoToLast),
                "P" => return Some(Message::ToggleAnimation),
                "T" => return Some(Message::AdjustSlideshowDelay(-1)),
                "L" => return Some(Message::ToggleLoop),
                "0" | ")" => return Some(Message::ResetTransform),
                ":" | ";" => return Some(Message::OpenCommand),
                _ => {}
            }
        }
        if let keyboard::Key::Named(n) = key {
            match n {
                keyboard::key::Named::ArrowRight => return Some(Message::Pan(50, 0)),
                keyboard::key::Named::ArrowLeft => return Some(Message::Pan(-50, 0)),
                keyboard::key::Named::ArrowUp => return Some(Message::Pan(0, -50)),
                keyboard::key::Named::ArrowDown => return Some(Message::Pan(0, 50)),
                _ => {}
            }
        }
    }
    match key {
        keyboard::Key::Character(c) => match c.as_str() {
            "q" => Some(Message::Close),
            "f" => Some(Message::FlipHorizontal),
            "+" | "=" => Some(Message::ZoomIn),
            "-" => Some(Message::ZoomOut),
            "1" => Some(Message::ActualSize),
            "0" => Some(Message::FitWindow),
            "r" => Some(Message::RotateCW),
            " " => Some(Message::ToggleSlideshow),
            "t" => Some(Message::AdjustSlideshowDelay(1)),
            "n" | "l" => Some(Message::Next),
            "p" | "h" => Some(Message::Prev),
            "g" => Some(Message::GoToFirst),
            "i" => Some(Message::ToggleInfo),
            "b" => Some(Message::CycleBackground),
            "a" => Some(Message::ToggleAntialias),
            "o" => Some(Message::ZoomOut),
            "." => Some(Message::NextFrame),
            ":" => Some(Message::OpenCommand),
            _ => None,
        },
        keyboard::Key::Named(n) => match n {
            keyboard::key::Named::ArrowRight => Some(Message::Next),
            keyboard::key::Named::ArrowLeft => Some(Message::Prev),
            keyboard::key::Named::ArrowUp => Some(Message::ZoomIn),
            keyboard::key::Named::ArrowDown => Some(Message::ZoomOut),
            keyboard::key::Named::Escape => Some(Message::Close),
            keyboard::key::Named::Space => Some(Message::ToggleSlideshow),
            keyboard::key::Named::F11 => Some(Message::ToggleFullscreen),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use iced::keyboard::{self, Modifiers};

    use super::{Bindings, handle_key_event};
    use crate::Message;

    #[test]
    fn shifted_actions_do_not_turn_into_unshifted_actions() {
        assert!(matches!(
            handle_key_event(&keyboard::Key::Character("R".into()), false, true, true),
            Some(Message::RotateCCW)
        ));
        assert!(matches!(
            handle_key_event(&keyboard::Key::Character(":".into()), false, true, true),
            Some(Message::OpenCommand)
        ));
        assert!(matches!(
            handle_key_event(&keyboard::Key::Character(";".into()), false, true, true),
            Some(Message::OpenCommand)
        ));
        assert!(
            handle_key_event(&keyboard::Key::Character("R".into()), true, true, false).is_none()
        );
    }

    #[test]
    fn hot_reload_keeps_last_valid_bindings_until_repaired() {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "lychee-bindings-{}-{}.toml",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut bindings = Bindings {
            path: Arc::new(path.clone()),
            stamp: None,
            rejected_stamp: None,
            entries: Arc::new(Default::default()),
        };
        let key = keyboard::Key::Named(keyboard::key::Named::ArrowRight);
        fs::write(&path, "[bindings]\n\"Ctrl+ArrowRight\" = \"goto 2\"\n").unwrap();
        assert_eq!(bindings.reload(), Ok(true));
        assert!(matches!(
            bindings.resolve(&key, Modifiers::CTRL),
            Some(Message::GoTo(2))
        ));
        let previous_subscription = bindings.clone();

        fs::write(&path, "[bindings]\n\"Ctrl+ArrowRight\" = \"goto -12\"\n").unwrap();
        assert!(bindings.reload().is_err());
        assert!(matches!(
            bindings.resolve(&key, Modifiers::CTRL),
            Some(Message::GoTo(2))
        ));
        fs::write(&path, "[bindings]\n\"Ctrl+ArrowLeft\" = \"reload\"\n").unwrap();
        assert_eq!(bindings.reload(), Ok(true));
        assert!(matches!(
            bindings.resolve(
                &keyboard::Key::Named(keyboard::key::Named::ArrowLeft),
                Modifiers::CTRL
            ),
            Some(Message::Reload)
        ));
        assert!(bindings.resolve(&key, Modifiers::CTRL).is_none());
        assert!(matches!(
            previous_subscription.resolve(&key, Modifiers::CTRL),
            Some(Message::GoTo(2))
        ));
        fs::remove_file(&path).unwrap();
        assert_eq!(bindings.reload(), Ok(true));
        assert!(
            bindings
                .resolve(
                    &keyboard::Key::Named(keyboard::key::Named::ArrowLeft),
                    Modifiers::CTRL
                )
                .is_none()
        );
        assert!(matches!(
            previous_subscription.resolve(&key, Modifiers::CTRL),
            Some(Message::GoTo(2))
        ));
    }

    #[test]
    fn shifted_character_and_named_bindings_match_with_exact_modifiers() {
        let entries = Bindings::parse(
            "[bindings]\n\"Shift+R\" = \"goto 2\"\n\"Ctrl+Escape\" = \"background #112233\"\n",
        )
        .unwrap();
        let bindings = Bindings {
            path: Arc::new(Default::default()),
            stamp: None,
            rejected_stamp: None,
            entries: Arc::new(entries),
        };
        let character = keyboard::Key::Character("R".into());
        assert!(matches!(
            bindings.resolve(&character, Modifiers::SHIFT),
            Some(Message::GoTo(2))
        ));
        assert!(bindings.resolve(&character, Modifiers::NONE).is_none());
        assert!(matches!(
            bindings.resolve(
                &keyboard::Key::Named(keyboard::key::Named::Escape),
                Modifiers::CTRL
            ),
            Some(Message::RunCommand(command)) if command == "background #112233"
        ));
    }

    #[test]
    fn malformed_key_and_command_are_rejected() {
        assert!(Bindings::parse("[bindings]\nx = \"goto 0\"\n").is_err());
        assert!(Bindings::parse("[bindings]\n\"Shift+NoKey\" = \"next\"\n").is_err());
    }
}
