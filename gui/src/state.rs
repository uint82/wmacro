//! shared application state behind an `Arc<Mutex>`: macro state, settings, hotkeys, and ui flags visible to every thread.

use crate::settings::{
    DEFAULT_THEME_NAME, Settings, default_abort_play_hotkey, default_abort_record_hotkey,
    default_capture_hotkey, default_step_play_hotkey,
};
use crate::ui::toolbox::ToolId;
use std::sync::{Arc, Mutex};
use wmacro_core_types::{Hotkey, Macro, MacroCommand};

#[derive(Debug, Clone, PartialEq)]
pub enum DelayUnit {
    Milliseconds,
    Seconds,
    Minutes,
    Hours,
}

impl DelayUnit {
    pub fn label(&self) -> &'static str {
        match self {
            DelayUnit::Milliseconds => "ms",
            DelayUnit::Seconds => "s",
            DelayUnit::Minutes => "m",
            DelayUnit::Hours => "h",
        }
    }

    pub fn to_ms(&self, value: f64) -> u64 {
        let ms = match self {
            DelayUnit::Milliseconds => value,
            DelayUnit::Seconds => value * 1_000.0,
            DelayUnit::Minutes => value * 60_000.0,
            DelayUnit::Hours => value * 3_600_000.0,
        };
        ms.max(1.0) as u64
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, Default)]
pub enum RecordHotkeyBehavior {
    Overwrite,
    #[default]
    Append,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum MacroRepeatMode {
    Once,
    Count(u32),
    Infinite,
}

#[derive(Debug)]
pub struct MacroState {
    pub recording: bool,
    pub record_paused: bool,
    pub playing: bool,
    pub play_paused: bool,

    pub current_macro: Option<Macro>,
    pub macro_name: String,

    pub events_captured: usize,
    pub events_played: usize,
    pub current_step: usize,
    pub current_loop: u32,

    pub speed_multiplier: f32,
    pub repeat_mode: MacroRepeatMode,
    pub repeat_count: u32,
    pub playback_options: wmacro_core_types::PlaybackOptions,

    pub record_hotkey: Option<Hotkey>,
    pub abort_record_hotkey: Option<Hotkey>,
    pub play_hotkey: Option<Hotkey>,
    pub abort_play_hotkey: Option<Hotkey>,
    pub step_play_hotkey: Option<Hotkey>,
    pub capture_hotkey: Option<Hotkey>,

    pub binding_record: bool,
    pub binding_abort_record: bool,
    pub binding_play: bool,
    pub binding_abort_play: bool,
    pub binding_step_play: bool,
    pub binding_capture: bool,

    pub play_kill: Option<Arc<std::sync::atomic::AtomicBool>>,
    pub play_paused_flag: Option<Arc<std::sync::atomic::AtomicBool>>,
    pub play_step_flag: Option<Arc<std::sync::atomic::AtomicBool>>,
    pub record_paused_flag: Option<Arc<std::sync::atomic::AtomicBool>>,

    pub recording_start: Option<std::time::SystemTime>,
    pub record_hotkey_behavior: RecordHotkeyBehavior,
    pub record_mouse: bool,
    pub record_movements: bool,
    pub record_keyboard: bool,

    pub undo_stack: Vec<Vec<MacroCommand>>,
    pub redo_stack: Vec<Vec<MacroCommand>>,

    /// row index of the last command appended outside the UI pass (e.g. by the recorder); the editor consumes it once to scroll to and flash the row.
    pub appended_row: Option<usize>,

    /// the `.wmr` file the current macro was opened from / last saved as;
    /// `File > Save` writes back here instead of redirecting to the config dir.
    pub current_file: Option<std::path::PathBuf>,
}

impl Default for MacroState {
    fn default() -> Self {
        Self {
            recording: false,
            record_paused: false,
            playing: false,
            play_paused: false,
            current_macro: None,
            macro_name: String::from("untitled"),
            events_captured: 0,
            events_played: 0,
            current_step: 0,
            current_loop: 0,
            speed_multiplier: 1.0,
            repeat_mode: MacroRepeatMode::Once,
            repeat_count: 1,
            playback_options: wmacro_core_types::PlaybackOptions::default(),
            record_hotkey: Some(Hotkey::plain(65)),
            abort_record_hotkey: default_abort_record_hotkey(),
            play_hotkey: Some(Hotkey::plain(66)),
            abort_play_hotkey: default_abort_play_hotkey(),
            step_play_hotkey: default_step_play_hotkey(),
            capture_hotkey: default_capture_hotkey(),
            binding_record: false,
            binding_abort_record: false,
            binding_play: false,
            binding_abort_play: false,
            binding_step_play: false,
            binding_capture: false,
            play_kill: None,
            play_paused_flag: None,
            play_step_flag: None,
            record_paused_flag: None,
            recording_start: None,
            record_hotkey_behavior: RecordHotkeyBehavior::default(),
            record_mouse: true,
            record_movements: true,
            record_keyboard: true,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            appended_row: None,
            current_file: None,
        }
    }
}

impl MacroState {
    pub const MAX_UNDO_HISTORY: usize = 100;

    // undo snapshots are full command lists, so the cap doubles as a memory guard; 100 is plenty for a working session.
    pub fn push_undo(&mut self) {
        let Some(m) = self.current_macro.as_ref() else {
            return;
        };
        self.undo_stack.push(m.commands.clone());
        if self.undo_stack.len() > Self::MAX_UNDO_HISTORY {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> bool {
        // popping an undo snapshot pushes the current state onto the redo stack, keeping the two histories perfectly balanced.
        let Some(snapshot) = self.undo_stack.pop() else {
            return false;
        };
        let Some(m) = self.current_macro.as_mut() else {
            return false;
        };
        self.redo_stack.push(m.commands.clone());
        m.commands = snapshot;
        self.events_captured = m.commands.len();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snapshot) = self.redo_stack.pop() else {
            return false;
        };
        let Some(m) = self.current_macro.as_mut() else {
            return false;
        };
        self.undo_stack.push(m.commands.clone());
        m.commands = snapshot;
        self.events_captured = m.commands.len();
        true
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ModalAction {
    Close,
    Quit,
    SaveAndQuit,
    QuitWithoutSaving,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AlertKind {
    Warning,
    DaemonError,
}

#[derive(Debug, Clone)]
pub struct ModalAlert {
    pub kind: AlertKind,
    pub title: String,
    pub message: String,
    pub note: Option<String>,
    pub footer_note: Option<String>,
    pub actions: Vec<(String, ModalAction)>,
    pub dismissible: bool,
    pub copied_at: Option<std::time::Instant>,
}

#[derive(Debug)]
pub struct AppState {
    pub cursor_x: i32,
    pub cursor_y: i32,
    pub active_capture: Option<(i32, i32)>,

    pub status_msg: String,

    pub macro_state: MacroState,
    pub unsaved_changes: bool,

    pub modal_alert: Option<ModalAlert>,

    pub theme_name: String,
    pub theme_manager: crate::ui::theme::ThemeManager,

    pub toolbox_recents: Vec<ToolId>,
    pub show_toolbox: bool,
    pub recents_collapsed: bool,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            cursor_x: 0,
            cursor_y: 0,
            active_capture: None,
            status_msg: String::from("Ready"),
            macro_state: MacroState::default(),
            unsaved_changes: false,
            modal_alert: None,
            theme_name: DEFAULT_THEME_NAME.to_string(),
            theme_manager: crate::ui::theme::ThemeManager::new(),
            toolbox_recents: Vec::new(),
            show_toolbox: true,
            recents_collapsed: false,
        }
    }
}

impl AppState {
    pub fn with_settings(settings: Settings) -> Self {
        // settings are the durable source of truth; state only mirrors them for the current session. TODO: drop the mirror and read directly.
        let mut app_state = Self::default();
        app_state.macro_state.record_hotkey = settings.record_hotkey;
        app_state.macro_state.abort_record_hotkey = settings.abort_record_hotkey;
        app_state.macro_state.play_hotkey = settings.play_hotkey;
        app_state.macro_state.abort_play_hotkey = settings.abort_play_hotkey;
        app_state.macro_state.step_play_hotkey = settings.step_play_hotkey;
        app_state.macro_state.capture_hotkey = settings.capture_hotkey;
        app_state.macro_state.speed_multiplier = settings.speed_multiplier;
        app_state.macro_state.repeat_mode = settings.repeat_mode;
        app_state.macro_state.repeat_count = settings.repeat_count;
        app_state.macro_state.playback_options = settings.playback_options;
        app_state.macro_state.record_hotkey_behavior = settings.record_hotkey_behavior;
        app_state.macro_state.record_mouse = settings.record_mouse;
        app_state.macro_state.record_movements = settings.record_movements;
        app_state.macro_state.record_keyboard = settings.record_keyboard;
        app_state.theme_name = settings.theme_name;
        app_state.toolbox_recents = settings.toolbox_recents;
        app_state.show_toolbox = settings.show_toolbox;
        app_state.recents_collapsed = settings.recents_collapsed;
        app_state
    }

    /// Records a successful macro edit: keeps the derived event count in sync and arms the close prompt.
    pub fn mark_macro_modified(&mut self) {
        if let Some(m) = self.macro_state.current_macro.as_ref() {
            self.macro_state.events_captured = m.commands.len();
        }
        self.unsaved_changes = true;
    }

    /// Replaces one command as a single undo step. Stale indices and identical replacements are ignored.
    pub fn replace_current_command(&mut self, idx: usize, cmd: MacroCommand) -> bool {
        let Some(current) = self.macro_state.current_macro.as_ref() else {
            return false;
        };
        let Some(current_cmd) = current.commands.get(idx) else {
            return false;
        };
        if current_cmd == &cmd {
            return false;
        }

        self.macro_state.push_undo();
        if let Some(m) = self.macro_state.current_macro.as_mut() {
            m.commands[idx] = cmd;
        }
        self.mark_macro_modified();
        true
    }

    pub fn to_settings(&self) -> Settings {
        Settings {
            record_hotkey: self.macro_state.record_hotkey,
            abort_record_hotkey: self.macro_state.abort_record_hotkey,
            play_hotkey: self.macro_state.play_hotkey,
            abort_play_hotkey: self.macro_state.abort_play_hotkey,
            step_play_hotkey: self.macro_state.step_play_hotkey,
            capture_hotkey: self.macro_state.capture_hotkey,
            speed_multiplier: self.macro_state.speed_multiplier,
            repeat_mode: self.macro_state.repeat_mode.clone(),
            repeat_count: self.macro_state.repeat_count,
            playback_options: self.macro_state.playback_options.clone(),
            record_hotkey_behavior: self.macro_state.record_hotkey_behavior.clone(),
            theme_name: self.theme_name.clone(),
            record_mouse: self.macro_state.record_mouse,
            record_movements: self.macro_state.record_movements,
            record_keyboard: self.macro_state.record_keyboard,
            toolbox_recents: self.toolbox_recents.clone(),
            show_toolbox: self.show_toolbox,
            recents_collapsed: self.recents_collapsed,
        }
    }
}

pub type SharedState = Arc<Mutex<AppState>>;

pub fn new_shared_state() -> SharedState {
    Arc::new(Mutex::new(AppState::with_settings(Settings::load())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with(commands: Vec<MacroCommand>) -> AppState {
        let mut state = AppState::default();
        let mut m = Macro::new("test");
        m.commands = commands;
        state.macro_state.current_macro = Some(m);
        state
    }

    fn comment(text: &str) -> MacroCommand {
        MacroCommand::Comment(text.to_string())
    }

    #[test]
    fn mark_macro_modified_sets_dirty_and_syncs_event_count() {
        let mut state = state_with(vec![comment("one"), comment("two")]);
        state.macro_state.events_captured = 0;

        state.mark_macro_modified();

        assert!(state.unsaved_changes);
        assert_eq!(state.macro_state.events_captured, 2);
    }

    #[test]
    fn replace_current_command_records_undo_and_marks_dirty() {
        let mut state = state_with(vec![comment("old")]);

        let replaced = state.replace_current_command(0, comment("new"));

        assert!(replaced);
        assert!(state.unsaved_changes);
        assert_eq!(state.macro_state.undo_stack.len(), 1);
        assert_eq!(
            state.macro_state.current_macro.as_ref().unwrap().commands[0],
            comment("new")
        );
    }

    #[test]
    fn replace_current_command_ignores_stale_index() {
        let mut state = state_with(vec![comment("old")]);

        let replaced = state.replace_current_command(1, comment("new"));

        assert!(!replaced);
        assert!(!state.unsaved_changes);
        assert!(state.macro_state.undo_stack.is_empty());
    }

    #[test]
    fn replace_current_command_ignores_unchanged_command() {
        let mut state = state_with(vec![comment("same")]);

        let replaced = state.replace_current_command(0, comment("same"));

        assert!(!replaced);
        assert!(!state.unsaved_changes);
        assert!(state.macro_state.undo_stack.is_empty());
    }

    #[test]
    fn undo_restores_command_replaced_through_modal_path() {
        let mut state = state_with(vec![comment("old")]);
        state.replace_current_command(0, comment("new"));

        assert!(state.macro_state.undo());

        assert_eq!(
            state.macro_state.current_macro.as_ref().unwrap().commands[0],
            comment("old")
        );
    }
}
