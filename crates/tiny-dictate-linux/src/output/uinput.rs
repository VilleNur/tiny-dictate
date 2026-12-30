use evdev::uinput::{VirtualDevice, VirtualDeviceBuilder};
use evdev::{AttributeSet, EventType, InputEvent, Key};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteShortcut {
    CtrlV,
    CtrlShiftV,
    ShiftInsert,
}

impl PasteShortcut {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ctrl+v" | "ctrl-v" => Ok(Self::CtrlV),
            "ctrl+shift+v" | "ctrl-shift-v" => Ok(Self::CtrlShiftV),
            "shift+insert" | "shift-insert" => Ok(Self::ShiftInsert),
            other => Err(format!(
                "unsupported paste_shortcut '{other}' (supported: ctrl+v, ctrl+shift+v, shift+insert)"
            )),
        }
    }
}

/// Persistent `/dev/uinput` virtual keyboard created once on daemon startup.
/// Keeping the device alive eliminates the ~100ms libinput registration delay on every paste.
pub struct VirtualKeyboard {
    dev: VirtualDevice,
}

impl VirtualKeyboard {
    pub fn create() -> Result<Self, String> {
        let mut keys = AttributeSet::<Key>::new();
        keys.insert(Key::KEY_LEFTCTRL);
        keys.insert(Key::KEY_LEFTSHIFT);
        keys.insert(Key::KEY_V);
        keys.insert(Key::KEY_INSERT);

        let dev = VirtualDeviceBuilder::new()
            .map_err(|e| format!("cannot open /dev/uinput ({e})"))?
            .name("tiny-dictate virtual keyboard")
            .with_keys(&keys)
            .map_err(|e| format!("failed to register virtual keys: {e}"))?
            .build()
            .map_err(|e| format!("failed to build uinput device: {e}"))?;

        Ok(Self { dev })
    }

    pub fn send_paste(&mut self, shortcut: PasteShortcut) -> Result<(), String> {
        let (mods, key): (&[Key], Key) = match shortcut {
            PasteShortcut::CtrlV => (&[Key::KEY_LEFTCTRL], Key::KEY_V),
            PasteShortcut::CtrlShiftV => (&[Key::KEY_LEFTCTRL, Key::KEY_LEFTSHIFT], Key::KEY_V),
            PasteShortcut::ShiftInsert => (&[Key::KEY_LEFTSHIFT], Key::KEY_INSERT),
        };

        let mut down = Vec::with_capacity(mods.len() + 1);
        for &m in mods {
            down.push(InputEvent::new(EventType::KEY, m.code(), 1));
        }
        down.push(InputEvent::new(EventType::KEY, key.code(), 1));
        self.dev
            .emit(&down)
            .map_err(|e| format!("uinput key-down failed: {e}"))?;

        thread::sleep(Duration::from_millis(12));

        let mut up = Vec::with_capacity(mods.len() + 1);
        up.push(InputEvent::new(EventType::KEY, key.code(), 0));
        for &m in mods.iter().rev() {
            up.push(InputEvent::new(EventType::KEY, m.code(), 0));
        }
        self.dev
            .emit(&up)
            .map_err(|e| format!("uinput key-up failed: {e}"))?;

        Ok(())
    }
}
