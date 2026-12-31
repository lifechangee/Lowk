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
    Lost,
}

fn printable(c: char) -> bool {
    !c.is_control() && !('\u{e000}'..='\u{f8ff}').contains(&c)
}

#[cfg(any(windows, test))]
pub(crate) fn layout_text(n: i32, buf: &[u16]) -> Option<char> {
    let len = usize::try_from(n).ok()?;
    char::decode_utf16(buf.iter().copied().take(len)).next()?.ok()
}

pub(crate) fn typed(raw: Raw, mods: Mods, text: impl FnOnce() -> Option<char>) -> Option<Typed> {
    let code = match raw {
        Raw::Key { code, down: true, .. } => code,
        Raw::Mouse { down: true, .. } => return Some(Typed::Click),
        _ => return None,
    };
    let text = text().filter(|c| printable(*c));
    let alt_gr = cfg!(windows) && mods.ctrl && mods.alt && !mods.meta;
    if alt_gr && text.is_some() {
        return text.map(Typed::Char);
    }
    let command = mods.ctrl || mods.meta;
    let letter = text
        .map(|c| c.to_ascii_lowercase())
        .filter(char::is_ascii_lowercase);
    let is = |c: char, key: &str| letter.map_or(code == key, |l| l == c);
    match code {
        "Backspace" if mods.meta => Some(Typed::Undo),
        "Backspace" if mods.alt || mods.ctrl => Some(Typed::WordBack),
        "Backspace" => Some(Typed::Back),
        _ if command && is('v', "KeyV") => Some(Typed::Paste),
        _ if command && is('z', "KeyZ") => Some(Typed::Undo),
        _ if command => None,
        "Enter" => Some(Typed::Enter),
        "Tab" => Some(Typed::Tab),
        "ArrowUp" | "ArrowDown" => Some(Typed::Vertical),
        _ if mods.alt && cfg!(windows) => None,
        _ => text.map(Typed::Char),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIFT: Mods = Mods {
        shift: true,
        ..Mods::NONE
    };

    fn press_text(code: &'static str, mods: Mods, text: Option<char>) -> Option<Typed> {
        let raw = Raw::Key {
            code,
            down: true,
            repeat: false,
        };
        typed(raw, mods, || text)
    }

    #[test]
    fn keys_become_characters_and_editing_steps() {
        let press = |code, mods| press_text(code, mods, None);
        assert_eq!(press_text("KeyA", Mods::NONE, Some('a')), Some(Typed::Char('a')));
        assert_eq!(press_text("Digit9", SHIFT, Some('(')), Some(Typed::Char('(')));
        assert_eq!(press("Backspace", Mods::ALT), Some(Typed::WordBack));
        assert_eq!(press("KeyV", Mods::META), Some(Typed::Paste));
        assert_eq!(press("KeyS", Mods::CTRL), None, "a shortcut types nothing");
        assert_eq!(press("F5", Mods::NONE), None);
        let up = Raw::Key {
            code: "KeyA",
            down: false,
            repeat: false,
        };
        assert_eq!(typed(up, Mods::NONE, || Some('a')), None);
    }

    #[test]
    fn the_layout_of_the_system_decides_the_character() {
        let ch = |c| Some(Typed::Char(c));
        assert_eq!(press_text("KeyA", Mods::NONE, Some('q')), ch('q'), "AZERTY");
        assert_eq!(press_text("Digit8", SHIFT, Some('(')), ch('('), "QWERTZ");
        assert_eq!(press_text("KeyS", Mods::NONE, Some('ы')), ch('ы'));
        assert_eq!(press_text("Numpad7", Mods::NONE, Some('7')), ch('7'));
        assert_eq!(press_text("Enter", Mods::NONE, Some('\r')), Some(Typed::Enter));
        assert_eq!(press_text("ArrowLeft", Mods::NONE, Some('\u{f702}')), None);
        assert_eq!(press_text("Escape", Mods::NONE, Some('\u{1b}')), None);
        assert_eq!(
            press_text("Period", Mods::META, Some('v')),
            Some(Typed::Paste),
            "Dvorak"
        );
        assert_eq!(press_text("KeyV", Mods::META, Some('k')), None, "Dvorak");
        assert_eq!(press_text("KeyV", Mods::META, Some('м')), Some(Typed::Paste));
        assert_eq!(press_text("KeyS", Mods::META, Some('s')), None);
    }

    #[test]
    fn a_key_the_system_gives_no_character_for_types_nothing() {
        assert_eq!(press_text("KeyA", Mods::NONE, None), None);
        assert_eq!(press_text("Digit9", SHIFT, None), None);
    }

    #[test]
    fn a_dead_key_types_nothing() {
        assert_eq!(layout_text(-1, &[0x00b4]), None);
        assert_eq!(layout_text(0, &[0, 0]), None);
        assert_eq!(layout_text(1, &[0x0061]), Some('a'));
    }

    #[cfg(not(windows))]
    #[test]
    fn option_types_the_brackets_of_other_layouts() {
        assert_eq!(press_text("Digit8", Mods::ALT, Some('{')), Some(Typed::Char('{')));
        assert_eq!(
            press_text(
                "KeyS",
                Mods {
                    ctrl: true,
                    ..Mods::ALT
                },
                Some('s')
            ),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn alt_gr_types_and_alt_alone_opens_a_menu() {
        let alt_gr = Mods {
            ctrl: true,
            ..Mods::ALT
        };
        assert_eq!(press_text("Digit7", alt_gr, Some('{')), Some(Typed::Char('{')));
        assert_eq!(press_text("Digit7", alt_gr, None), None);
        assert_eq!(press_text("KeyF", Mods::ALT, Some('f')), None);
    }
}
