pub mod clipboard;
pub mod command;
pub mod uinput;

use crate::output::uinput::{PasteShortcut, VirtualKeyboard};
use tiny_dictate_core::config::OutputConfig;
use tiny_dictate_core::pipeline::TranscriptContext;
use std::thread;
use std::time::Duration;

/// Extensible output sink trait (clipboard, paste, external command, future portal/overlay/etc.).
pub trait OutputSink: Send {
    fn name(&self) -> &'static str;
    fn emit(&mut self, text: &str, ctx: &TranscriptContext) -> Result<(), String>;
}

pub struct CommandSink {
    command: String,
}

impl OutputSink for CommandSink {
    fn name(&self) -> &'static str {
        "command"
    }

    fn emit(&mut self, text: &str, ctx: &TranscriptContext) -> Result<(), String> {
        command::run_hook(&self.command, text, ctx)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimaryOutput {
    Paste(PasteShortcut),
    Clipboard,
    None,
}

/// Dispatches finalized text to the active primary output (keeping `/dev/uinput` persistent
/// across live preset switches) plus any configured external hook command.
pub struct OutputDispatcher {
    primary: PrimaryOutput,
    kbd: Option<VirtualKeyboard>,
    paste_delay: Duration,
    restore_clipboard: bool,
    restore_delay: Duration,
    extra_sinks: Vec<Box<dyn OutputSink>>,
}

impl OutputDispatcher {
    pub fn from_config(cfg: &OutputConfig) -> Result<Self, String> {
        let shortcut = PasteShortcut::parse(&cfg.paste_shortcut)?;
        let mode = cfg.mode.trim().to_ascii_lowercase();
        let primary = match mode.as_str() {
            "paste" => PrimaryOutput::Paste(shortcut),
            "paste_terminal" => PrimaryOutput::Paste(PasteShortcut::CtrlShiftV),
            "clipboard" => PrimaryOutput::Clipboard,
            "command" | "none" => PrimaryOutput::None,
            other => {
                return Err(format!(
                    "unknown output.mode '{other}' (expected: paste, paste_terminal, clipboard, command, none)"
                ));
            }
        };

        let mut extra_sinks: Vec<Box<dyn OutputSink>> = Vec::new();
        if mode == "command" {
            let cmd = cfg
                .hook_command
                .clone()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    "output.mode = 'command' requires output.hook_command to be set".to_string()
                })?;
            extra_sinks.push(Box::new(CommandSink { command: cmd }));
        } else if let Some(cmd) = &cfg.hook_command
            && !cmd.trim().is_empty()
        {
            extra_sinks.push(Box::new(CommandSink {
                command: cmd.clone(),
            }));
        }

        // Create persistent /dev/uinput device once if paste is enabled (or if user switches to it later).
        let kbd = if matches!(primary, PrimaryOutput::Paste(_)) {
            Self::try_init_kbd(&cfg.paste_shortcut)
        } else {
            None
        };

        Ok(Self {
            primary,
            kbd,
            paste_delay: Duration::from_millis(cfg.paste_delay_ms),
            restore_clipboard: cfg.restore_clipboard,
            restore_delay: Duration::from_millis(cfg.restore_delay_ms),
            extra_sinks,
        })
    }

    fn try_init_kbd(label: &str) -> Option<VirtualKeyboard> {
        match VirtualKeyboard::create() {
            Ok(dev) => {
                eprintln!("[output] persistent /dev/uinput virtual keyboard ready ({label})");
                Some(dev)
            }
            Err(e) => {
                eprintln!("[output] warning: {e}; falling back to clipboard-only mode");
                None
            }
        }
    }

    /// Switches the active output preset at runtime without restarting the daemon.
    pub fn set_preset(&mut self, preset: &str) -> Result<String, String> {
        let p = preset.trim().to_ascii_lowercase();
        match p.as_str() {
            "paste" | "ctrl+v" => {
                if self.kbd.is_none() {
                    self.kbd = Self::try_init_kbd("ctrl+v");
                }
                self.primary = PrimaryOutput::Paste(PasteShortcut::CtrlV);
            }
            "paste_terminal" | "terminal" | "ctrl+shift+v" => {
                if self.kbd.is_none() {
                    self.kbd = Self::try_init_kbd("ctrl+shift+v");
                }
                self.primary = PrimaryOutput::Paste(PasteShortcut::CtrlShiftV);
            }
            "shift+insert" => {
                if self.kbd.is_none() {
                    self.kbd = Self::try_init_kbd("shift+insert");
                }
                self.primary = PrimaryOutput::Paste(PasteShortcut::ShiftInsert);
            }
            "clipboard" | "copy" => {
                self.primary = PrimaryOutput::Clipboard;
            }
            "none" => {
                self.primary = PrimaryOutput::None;
            }
            other => {
                return Err(format!(
                    "unknown output preset '{other}' (expected: paste, paste_terminal, clipboard, none)"
                ));
            }
        }
        Ok(self.preset_name().to_string())
    }

    pub fn preset_name(&self) -> &'static str {
        match self.primary {
            PrimaryOutput::Paste(PasteShortcut::CtrlV) => "paste",
            PrimaryOutput::Paste(PasteShortcut::CtrlShiftV) => "paste_terminal",
            PrimaryOutput::Paste(PasteShortcut::ShiftInsert) => "shift+insert",
            PrimaryOutput::Clipboard => "clipboard",
            PrimaryOutput::None => "none",
        }
    }

    pub fn set_restore_clipboard(&mut self, enabled: bool) {
        self.restore_clipboard = enabled;
    }

    pub fn mode_label(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        match self.primary {
            PrimaryOutput::Paste(shortcut) => {
                if self.kbd.is_some() {
                    parts.push(match shortcut {
                        PasteShortcut::CtrlV => "Paste (Ctrl+V)",
                        PasteShortcut::CtrlShiftV => "Terminal (Ctrl+Shift+V)",
                        PasteShortcut::ShiftInsert => "Paste (Shift+Insert)",
                    });
                } else {
                    parts.push("Clipboard (uinput unavailable)");
                }
            }
            PrimaryOutput::Clipboard => parts.push("Copy Only"),
            PrimaryOutput::None => {}
        }
        for s in &self.extra_sinks {
            parts.push(s.name());
        }
        if parts.is_empty() {
            "None".to_string()
        } else {
            parts.join(" + ")
        }
    }

    pub fn emit(&mut self, text: &str, ctx: &TranscriptContext) -> Vec<String> {
        let mut errors = Vec::new();

        match self.primary {
            PrimaryOutput::Paste(shortcut) => {
                if let Err(e) = self.emit_paste(text, shortcut) {
                    errors.push(format!("paste: {e}"));
                }
            }
            PrimaryOutput::Clipboard => {
                if let Err(e) = clipboard::write_text(text, false) {
                    errors.push(format!("clipboard: {e}"));
                }
            }
            PrimaryOutput::None => {}
        }

        for sink in &mut self.extra_sinks {
            if let Err(e) = sink.emit(text, ctx) {
                errors.push(format!("{}: {e}", sink.name()));
            }
        }
        errors
    }

    fn emit_paste(&mut self, text: &str, shortcut: PasteShortcut) -> Result<(), String> {
        let previous = if self.restore_clipboard && self.kbd.is_some() {
            clipboard::read_text()
        } else {
            None
        };

        let sensitive = self.restore_clipboard && self.kbd.is_some();
        clipboard::write_text(text, sensitive)?;

        if let Some(kbd) = self.kbd.as_mut() {
            thread::sleep(self.paste_delay);
            kbd.send_paste(shortcut)?;

            if let Some(prev_text) = previous {
                let delay = self.restore_delay;
                thread::Builder::new()
                    .name("clipboard-restore".into())
                    .spawn(move || {
                        thread::sleep(delay);
                        let _ = clipboard::write_text(&prev_text, true);
                    })
                    .ok();
            }
        }
        Ok(())
    }
}
