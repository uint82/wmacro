//! batch editor actions (delete, duplicate, copy/paste, move) collected during rendering and applied afterward.

use super::super::modals::Modal;
use super::IdeState;
use crate::state::{DelayUnit, SharedState};
use crate::ui::modals::delay::DelayModal;
use crate::ui::modals::modal_from_command;
use wmacro_core_types::{Macro, MacroCommand};

#[derive(Default)]
pub struct EditorActions {
    pub delete_selected: bool,
    pub duplicate_selected: bool,
    pub copy_selected: bool,
    pub paste_after: Option<usize>,
    pub paste_end: bool,
    pub select_all: bool,
    pub deselect_all: bool,
    pub bulk_delay: bool,
    pub move_up: bool,
    pub move_down: bool,
    pub move_payload: Option<(Vec<usize>, usize)>,
    pub edit_selected: bool,
    pub fold_toggle: Option<usize>,
    /// row + text committed from the inline editor popup; applied after the rendering lock is released.
    pub pending_inline_commit: Option<(usize, String)>,
}

pub fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

pub fn modal_for_selection(m: &Macro, ide: &IdeState) -> Option<Modal> {
    let idx = ide.selected.iter().min().copied()?;
    let cmd = m.commands.get(idx)?;
    modal_from_command(cmd, idx)
}

fn deduplicate_label_name(base_name: &str, commands: &[MacroCommand]) -> String {
    // label targets must stay unique or jumps become ambiguous, so keep appending a counter until the name is free.
    let mut candidate = format!("{}_copy", base_name);
    let mut counter = 1;
    loop {
        let exists = commands
            .iter()
            .any(|cmd| matches!(cmd, MacroCommand::Label(existing) if existing == &candidate));
        if !exists {
            return candidate;
        }
        counter += 1;
        candidate = format!("{}_copy{}", base_name, counter);
    }
}

pub(crate) fn rename_label_if_needed(cmd: &mut MacroCommand, commands: &[MacroCommand]) {
    if let MacroCommand::Label(name) = cmd {
        *name = deduplicate_label_name(name, commands);
    }
}

fn sorted_indices(ide: &IdeState) -> Vec<usize> {
    let mut idxs: Vec<usize> = ide.selected.iter().copied().collect();
    idxs.sort_unstable();
    idxs
}

pub(crate) fn handle_move_up(ide: &mut IdeState, commands: &mut [MacroCommand]) -> bool {
    let idxs = sorted_indices(ide);
    ide.selected.clear();
    let mut moved = false;
    for &idx in &idxs {
        if idx > 0 {
            commands.swap(idx, idx - 1);
            ide.selected.insert(idx - 1);
            moved = true;
        }
    }
    moved
}

pub(crate) fn handle_move_down(ide: &mut IdeState, commands: &mut [MacroCommand]) -> bool {
    let mut idxs: Vec<usize> = ide.selected.iter().copied().collect();
    idxs.sort_unstable_by(|a, b| b.cmp(a));
    ide.selected.clear();
    let max_idx = commands.len().saturating_sub(1);
    let mut moved = false;
    for &idx in &idxs {
        if idx < max_idx {
            commands.swap(idx, idx + 1);
            ide.selected.insert(idx + 1);
            moved = true;
        }
    }
    moved
}

fn handle_copy(ide: &mut IdeState, commands: &[MacroCommand]) {
    // TODO: persist the internal clipboard across restarts; right now a copy-paste round trip dies with the app.
    let idxs = sorted_indices(ide);
    ide.clipboard = idxs
        .iter()
        .filter_map(|&i| commands.get(i).cloned())
        .collect();
}

fn handle_duplicate(ide: &mut IdeState, commands: &mut Vec<MacroCommand>) -> bool {
    let idxs = sorted_indices(ide);
    let to_duplicate: Vec<MacroCommand> = idxs
        .iter()
        .filter_map(|&i| commands.get(i).cloned())
        .collect();
    if to_duplicate.is_empty() {
        return false;
    }

    let insert_idx = idxs
        .last()
        .copied()
        .map(|i| i + 1)
        .unwrap_or(commands.len());

    for (i, original) in to_duplicate.iter().enumerate() {
        let mut cloned = original.clone();
        rename_label_if_needed(&mut cloned, commands);
        commands.insert(insert_idx + i, cloned);
    }
    true
}

fn handle_paste_at(ide: &IdeState, commands: &mut Vec<MacroCommand>, insert_idx: usize) -> bool {
    if ide.clipboard.is_empty() {
        return false;
    }

    for (i, original) in ide.clipboard.iter().enumerate() {
        let mut cloned = original.clone();
        rename_label_if_needed(&mut cloned, commands);
        commands.insert(insert_idx + i, cloned);
    }
    true
}

fn handle_delete(ide: &mut IdeState, commands: &mut Vec<MacroCommand>) -> bool {
    let mut idxs: Vec<usize> = ide.selected.iter().copied().collect();
    if idxs.is_empty() {
        return false;
    }
    idxs.sort_unstable_by(|a, b| b.cmp(a));
    for &idx in &idxs {
        commands.remove(idx);
    }
    ide.selected.clear();
    true
}

fn handle_move_payload(
    ide: &mut IdeState,
    commands: &mut Vec<MacroCommand>,
    from_indices: &[usize],
    to_idx: usize,
) -> bool {
    if from_indices.is_empty() {
        return false;
    }

    let mut sorted_from = from_indices.to_vec();
    sorted_from.sort_unstable();

    let to_move: Vec<MacroCommand> = sorted_from.iter().map(|&i| commands[i].clone()).collect();

    for &i in sorted_from.iter().rev() {
        commands.remove(i);
    }

    let actual_target = to_idx.min(commands.len());
    for (offset, cmd) in to_move.into_iter().enumerate() {
        commands.insert(actual_target + offset, cmd);
    }

    ide.selected.clear();
    for offset in 0..from_indices.len() {
        ide.selected.insert(actual_target + offset);
    }
    true
}

pub fn handle_editor_actions(state: &SharedState, ide: &mut IdeState, actions: &EditorActions) {
    // action flags are consumed once per frame, after all widgets have voted; this is the single funnel that mutates the macro.
    if actions.deselect_all {
        ide.selected.clear();
    }

    let mut s = state.lock().unwrap_or_else(|e| {
        log::error!("State mutex poisoned: {e}");
        e.into_inner()
    });

    if actions.bulk_delay {
        // only delays are valid bulk targets; anything else in the selection
        // (clicks, keys, conditions, …) is left out so it can never be overwritten.
        let delay_idxs: Vec<usize> = s
            .macro_state
            .current_macro
            .as_ref()
            .map(|m| m.delay_indices(ide.selected.iter().copied()))
            .unwrap_or_default();
        if !delay_idxs.is_empty() {
            ide.modal = Modal::Widget(Box::new(DelayModal {
                value: 100,
                unit: DelayUnit::Milliseconds,
                target_indices: delay_idxs,
                duration_text: "100".to_string(),
                edit_idx: None,
            }));
        }
    }

    let mutates = actions.move_up
        || actions.move_down
        || actions.duplicate_selected
        || actions.paste_after.is_some()
        || actions.paste_end
        || actions.delete_selected
        || actions.move_payload.is_some();

    if mutates {
        s.macro_state.push_undo();
    }

    if actions.select_all
        && let Some(m) = s.macro_state.current_macro.as_ref()
    {
        ide.selected = (0..m.commands.len()).collect();
    }

    if actions.edit_selected
        && let Some(m) = s.macro_state.current_macro.as_ref()
        && let Some(modal) = modal_for_selection(m, ide)
    {
        ide.modal = modal;
    }

    if let Some(idx) = actions.fold_toggle {
        super::row::toggle_fold(ide, idx);
    }

    let mut changed = false;

    if actions.move_up {
        if let Some(m) = s.macro_state.current_macro.as_mut() {
            changed |= handle_move_up(ide, &mut m.commands);
        }
        let moved = ide.selected.len();
        s.status_msg = format!("Moved {moved} command{} up", plural(moved));
    }

    if actions.move_down {
        if let Some(m) = s.macro_state.current_macro.as_mut() {
            changed |= handle_move_down(ide, &mut m.commands);
        }
        let moved = ide.selected.len();
        s.status_msg = format!("Moved {moved} command{} down", plural(moved));
    }

    if actions.copy_selected {
        if let Some(m) = s.macro_state.current_macro.as_ref() {
            handle_copy(ide, &m.commands);
        }
        let count = ide.clipboard.len();
        s.status_msg = format!("Copied {count} command{}", plural(count));
    }

    if actions.duplicate_selected {
        let duplicated = ide.selected.len();
        if let Some(m) = s.macro_state.current_macro.as_mut() {
            changed |= handle_duplicate(ide, &mut m.commands);
        }
        s.status_msg = format!("Duplicated {duplicated} command{}", plural(duplicated));
    }

    if let Some(target_idx) = actions.paste_after {
        let pasted = ide.clipboard.len();
        if let Some(m) = s.macro_state.current_macro.as_mut() {
            changed |= handle_paste_at(ide, &mut m.commands, target_idx + 1);
        }
        s.status_msg = format!("Pasted {pasted} command{}", plural(pasted));
    }

    if actions.paste_end {
        let pasted = ide.clipboard.len();
        if let Some(m) = s.macro_state.current_macro.as_mut() {
            for cmd in ide.clipboard.iter() {
                m.commands.push(cmd.clone());
            }
            changed |= pasted > 0;
        }
        s.status_msg = format!("Pasted {pasted} command{}", plural(pasted));
    }

    if actions.delete_selected {
        let deleted = ide.selected.len();
        if let Some(m) = s.macro_state.current_macro.as_mut() {
            changed |= handle_delete(ide, &mut m.commands);
        }
        s.status_msg = format!("Deleted {deleted} command{}", plural(deleted));
    }

    if let Some((from_indices, to_idx)) = &actions.move_payload {
        if let Some(m) = s.macro_state.current_macro.as_mut() {
            changed |= handle_move_payload(ide, &mut m.commands, from_indices, *to_idx);
        }
        let moved = from_indices.len();
        s.status_msg = format!("Moved {moved} command{}", plural(moved));
    }

    if let Some((row, text)) = actions.pending_inline_commit.as_ref() {
        s.macro_state.push_undo();
        if let Some(m) = s.macro_state.current_macro.as_mut()
            && let Some(cmd) = m.commands.get_mut(*row)
            && let Some((label, previous)) = super::inline::edit_field(cmd, Some(text))
            && previous != *text
        {
            changed = true;
            s.status_msg = format!("Updated {} → \"{}\"", label, text);
        }
    }

    if changed {
        s.mark_macro_modified();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AppState;
    use std::sync::{Arc, Mutex};

    fn state_with(commands: Vec<MacroCommand>) -> SharedState {
        let mut state = AppState::default();
        let mut m = Macro::new("test");
        m.commands = commands;
        state.macro_state.current_macro = Some(m);
        state.macro_state.events_captured = state
            .macro_state
            .current_macro
            .as_ref()
            .unwrap()
            .commands
            .len();
        Arc::new(Mutex::new(state))
    }

    fn comment(text: &str) -> MacroCommand {
        MacroCommand::Comment(text.to_string())
    }

    #[test]
    fn delete_selected_marks_macro_dirty() {
        let state = state_with(vec![comment("one"), comment("two")]);
        let mut ide = IdeState::default();
        ide.selected.insert(0);
        let actions = EditorActions {
            delete_selected: true,
            ..Default::default()
        };

        handle_editor_actions(&state, &mut ide, &actions);

        let s = state.lock().unwrap();
        assert!(s.unsaved_changes);
        assert_eq!(s.macro_state.events_captured, 1);
    }

    #[test]
    fn move_up_marks_macro_dirty() {
        let state = state_with(vec![comment("one"), comment("two")]);
        let mut ide = IdeState::default();
        ide.selected.insert(1);
        let actions = EditorActions {
            move_up: true,
            ..Default::default()
        };

        handle_editor_actions(&state, &mut ide, &actions);

        let s = state.lock().unwrap();
        assert!(s.unsaved_changes);
        assert_eq!(
            s.macro_state.current_macro.as_ref().unwrap().commands[0],
            comment("two")
        );
    }

    #[test]
    fn move_up_at_top_does_not_mark_macro_dirty() {
        let state = state_with(vec![comment("one"), comment("two")]);
        let mut ide = IdeState::default();
        ide.selected.insert(0);
        let actions = EditorActions {
            move_up: true,
            ..Default::default()
        };

        handle_editor_actions(&state, &mut ide, &actions);

        assert!(!state.lock().unwrap().unsaved_changes);
    }

    #[test]
    fn paste_with_empty_clipboard_does_not_mark_macro_dirty() {
        let state = state_with(vec![comment("one")]);
        let mut ide = IdeState::default();
        let actions = EditorActions {
            paste_end: true,
            ..Default::default()
        };

        handle_editor_actions(&state, &mut ide, &actions);

        let s = state.lock().unwrap();
        assert!(!s.unsaved_changes);
        assert_eq!(
            s.macro_state.current_macro.as_ref().unwrap().commands.len(),
            1
        );
    }
}
