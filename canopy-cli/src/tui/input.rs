use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton as CtMouseButton,
    MouseEvent, MouseEventKind,
};
use nsh_platform_tui::{Input, Modifiers, MouseButton, MouseInput, MouseKind};

pub(crate) fn translate_modifiers(mods: KeyModifiers) -> Modifiers {
    Modifiers {
        shift: mods.contains(KeyModifiers::SHIFT),
        ctrl: mods.contains(KeyModifiers::CONTROL),
        alt: mods.contains(KeyModifiers::ALT),
        cmd: mods.contains(KeyModifiers::SUPER) || mods.contains(KeyModifiers::META),
        alt_graph: false,
    }
}

pub(crate) fn translate_key(event: KeyEvent) -> Option<Input> {
    let modifiers = translate_modifiers(event.modifiers);

    let key = match event.code {
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Enter => "Enter".to_owned(),
        KeyCode::Esc => "Escape".to_owned(),
        KeyCode::Backspace => "Backspace".to_owned(),
        KeyCode::Delete => "Delete".to_owned(),
        KeyCode::Tab => "Tab".to_owned(),
        KeyCode::BackTab => "Tab".to_owned(),
        KeyCode::Left => "ArrowLeft".to_owned(),
        KeyCode::Right => "ArrowRight".to_owned(),
        KeyCode::Up => "ArrowUp".to_owned(),
        KeyCode::Down => "ArrowDown".to_owned(),
        KeyCode::Home => "Home".to_owned(),
        KeyCode::End => "End".to_owned(),
        KeyCode::PageUp => "PageUp".to_owned(),
        KeyCode::PageDown => "PageDown".to_owned(),
        KeyCode::Insert => "Insert".to_owned(),
        KeyCode::F(n) => format!("F{n}"),
        _ => return None,
    };

    match event.kind {
        KeyEventKind::Press => Some(Input::Key {
            key,
            modifiers,
            release: false,
        }),
        KeyEventKind::Repeat => Some(Input::KeyRepeat { key, modifiers }),
        KeyEventKind::Release => Some(Input::Key {
            key,
            modifiers,
            release: true,
        }),
    }
}

pub(crate) fn translate_mouse(event: MouseEvent) -> Option<Input> {
    let kind = match event.kind {
        MouseEventKind::Down(button) => MouseKind::Down(translate_button(button)),
        MouseEventKind::Up(button) => MouseKind::Up(translate_button(button)),
        MouseEventKind::Drag(_) | MouseEventKind::Moved => MouseKind::Move,
        MouseEventKind::ScrollDown => MouseKind::Wheel { x: 0, y: 1 },
        MouseEventKind::ScrollUp => MouseKind::Wheel { x: 0, y: -1 },
        MouseEventKind::ScrollLeft => MouseKind::Wheel { x: -1, y: 0 },
        MouseEventKind::ScrollRight => MouseKind::Wheel { x: 1, y: 0 },
    };

    let mut mouse = MouseInput::default();
    mouse.kind = kind;
    mouse.column = event.column;
    mouse.row = event.row;
    mouse.modifiers = translate_modifiers(event.modifiers);

    Some(Input::Mouse(mouse))
}

fn translate_button(button: CtMouseButton) -> MouseButton {
    match button {
        CtMouseButton::Left => MouseButton::Left,
        CtMouseButton::Right => MouseButton::Right,
        CtMouseButton::Middle => MouseButton::Middle,
    }
}

pub(crate) fn translate_event(event: Event) -> Option<Input> {
    match event {
        Event::Key(key) => translate_key(key),
        Event::Mouse(mouse) => translate_mouse(mouse),
        Event::Paste(text) => Some(Input::Paste(text)),
        Event::FocusGained => Some(Input::Focus(true)),
        Event::FocusLost => Some(Input::Focus(false)),
        Event::Resize(_, _) => None,
    }
}
