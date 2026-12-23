use crate::matcher::Raw;
use lowk_types::Mods;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typed {
    Char(char),
    Back,
    WordBack,
    Tab,
    Enter,
    Vertical,
    Paste,
    Undo,
    Click,
}

const PLAIN: &[(&str, char, char)] = &[
    ("Digit1", '1', '!'),
    ("Digit2", '2', '@'),
    ("Digit3", '3', '#'),
    ("Digit4", '4', '$'),
    ("Digit5", '5', '%'),
    ("Digit6", '6', '^'),
    ("Digit7", '7', '&'),
    ("Digit8", '8', '*'),
    ("Digit9", '9', '('),
    ("Digit0", '0', ')'),
    ("Minus", '-', '_'),
    ("Equal", '=', '+'),
    ("BracketLeft", '[', '{'),
    ("BracketRight", ']', '}'),
    ("Backslash", '\\', '|'),
    ("Semicolon", ';', ':'),
    ("Quote", '\'', '"'),
    ("Comma", ',', '<'),
    ("Period", '.', '>'),
    ("Slash", '/', '?'),
    ("Backquote", '`', '~'),
    ("Space", ' ', ' '),
];

pub(crate) fn typed(raw: Raw, mods: Mods) -> Option<Typed> {
    let code = match raw {
        Raw::Key { code, down: true, .. } => code,
        Raw::Mouse { down: true, .. } => return Some(Typed::Click),
        _ => return None,
    };
    let command = mods.ctrl || mods.meta;
    match code {
        "Backspace" if mods.meta => Some(Typed::Undo),
        "Backspace" if mods.alt || mods.ctrl => Some(Typed::WordBack),
        "Backspace" => Some(Typed::Back),
        "KeyV" if command => Some(Typed::Paste),
        "KeyZ" if command => Some(Typed::Undo),
        _ if command => None,
        "Enter" => Some(Typed::Enter),
        "Tab" => Some(Typed::Tab),
        "ArrowUp" | "ArrowDown" => Some(Typed::Vertical),
        _ if mods.alt => None,
        _ => match code.strip_prefix("Key").and_then(|k| k.chars().next()) {
            Some(c) if mods.shift => Some(Typed::Char(c)),
            Some(c) => Some(Typed::Char(c.to_ascii_lowercase())),
            None => PLAIN
                .iter()
                .find(|(k, ..)| *k == code)
                .map(|&(_, plain, shifted)| Typed::Char(if mods.shift { shifted } else { plain })),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: &'static str, mods: Mods) -> Option<Typed> {
        let raw = Raw::Key {
            code,
            down: true,
            repeat: false,
        };
        typed(raw, mods)
    }

    #[test]
    fn keys_become_characters_and_editing_steps() {
        let shift = Mods {
            shift: true,
            ..Mods::NONE
        };
        assert_eq!(press("KeyA", Mods::NONE), Some(Typed::Char('a')));
        assert_eq!(press("KeyA", shift), Some(Typed::Char('A')));
        assert_eq!(press("Digit9", shift), Some(Typed::Char('(')));
        assert_eq!(press("Backspace", Mods::ALT), Some(Typed::WordBack));
        assert_eq!(press("KeyV", Mods::META), Some(Typed::Paste));
        assert_eq!(press("KeyS", Mods::CTRL), None, "a shortcut types nothing");
        assert_eq!(press("F5", Mods::NONE), None);
        let up = Raw::Key {
            code: "KeyA",
            down: false,
            repeat: false,
        };
        assert_eq!(typed(up, Mods::NONE), None);
    }
}
