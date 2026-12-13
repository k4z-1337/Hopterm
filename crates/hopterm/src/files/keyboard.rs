//! Files handles navigation only when it owns the keyboard. Editing a path or
//! filter leaves selection, clipboard shortcuts and arrow keys with TextEdit.
use super::{Files, Selection, select, visible};
use egui::{
    Event, Id, Key, TextEdit, Ui,
    text::{CCursor, CCursorRange},
};

pub(super) const ROW: f32 = 33.;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Action {
    Move(Key, bool),
    SelectAll,
    Parent,
    Open,
    Enter,
    Escape,
    Cycle(bool),
    Path,
    Filter,
    Hidden,
    Refresh,
    NewFolder,
    Rename,
    Edit,
    NewFile,
    Delete,
    Permissions,
    Compare,
    Upload,
    Download,
    Relay,
    Options,
}

pub(super) fn read(ui: &Ui, editing: bool) -> Option<Action> {
    ui.input_mut(|input| {
        let (index, action) = input.events.iter().enumerate().find_map(|(index, event)| {
            let Event::Key {
                key,
                modifiers: m,
                pressed: true,
                repeat,
                ..
            } = event
            else {
                return None;
            };
            let action = match *key {
                Key::L if m.command && !m.shift && !m.alt => Action::Path,
                Key::F if m.command && !m.shift && !m.alt => Action::Filter,
                Key::Escape if m.is_none() => Action::Escape,
                Key::Tab if !m.command && !m.ctrl && !m.alt => Action::Cycle(m.shift),
                Key::Enter if m.is_none() => Action::Enter,
                _ if editing => return None,
                Key::ArrowUp if m.alt && !m.command => Action::Parent,
                Key::Enter if m.alt && !m.command && !m.shift => Action::Permissions,
                Key::F10 if m.shift && !m.command => Action::Options,
                _ if m.alt || (m.ctrl && !m.command) => return None,
                Key::A if m.command && !m.shift => Action::SelectAll,
                Key::N if m.command && !m.shift => Action::NewFolder,
                Key::H if m.command && !m.shift && !m.mac_cmd => Action::Hidden,
                Key::Period if m.command && m.shift => Action::Hidden,
                Key::U if m.command && !m.shift => Action::Upload,
                Key::D if m.command && !m.shift => Action::Download,
                Key::S if m.command && m.shift => Action::Relay,
                Key::M if m.command && m.shift => Action::Compare,
                _ if m.command => return None,
                Key::ArrowUp
                | Key::ArrowDown
                | Key::Home
                | Key::End
                | Key::PageUp
                | Key::PageDown => Action::Move(*key, m.shift),
                Key::Backspace | Key::ArrowLeft if !m.shift => Action::Parent,
                Key::ArrowRight if !m.shift => Action::Open,
                Key::F2 if !m.shift => Action::Rename,
                Key::F4 if m.shift => Action::NewFile,
                Key::F4 => Action::Edit,
                Key::Delete if !m.shift => Action::Delete,
                Key::F5 if !m.shift => Action::Refresh,
                _ => return None,
            };
            (!repeat || matches!(action, Action::Move(..))).then_some((index, action))
        })?;
        input.events.remove(index);
        Some(action)
    })
}

pub(super) fn focus_text(ui: &Ui, id: Id, text: &str) {
    ui.memory_mut(|memory| memory.request_focus(id));
    let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(
        CCursor::new(0),
        CCursor::new(text.chars().count()),
    )));
    TextEdit::store_state(ui.ctx(), id, state);
}

pub(super) fn navigate(f: &mut Files, key: Key, extend: bool, height: f32) {
    let query = f.search.to_lowercase();
    let rows: Vec<_> = f
        .entries
        .iter()
        .filter(|e| !e.is_link && visible(e, f.hidden, &query))
        .collect();
    let Some(last) = rows.len().checked_sub(1) else {
        return;
    };
    let current = rows
        .iter()
        .position(|e| Some(&e.name) == f.selected.as_ref());
    let page = ((height / ROW).floor() as usize).max(1);
    let index = match key {
        Key::Home => 0,
        Key::End => last,
        Key::ArrowUp | Key::PageUp => current.map_or(last, |n| {
            n.saturating_sub(if key == Key::PageUp { page } else { 1 })
        }),
        _ => current.map_or(0, |n| {
            (n + if key == Key::PageDown { page } else { 1 }).min(last)
        }),
    };
    let name = rows[index].name.clone();
    let modifiers = if extend {
        egui::Modifiers::SHIFT
    } else {
        egui::Modifiers::NONE
    };
    select(f, Some(Selection::One(name, modifiers)));
}
