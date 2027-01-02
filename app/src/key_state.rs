//! Asks Windows which keys are down right now. Used only while the ripple runs and
//! while the user records a macro. No keyboard hook is installed.

use protocol::keys;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

/// Record numbers of the keys that are down. Fn never reaches Windows, so it is missing.
pub fn pressed() -> Vec<usize> {
    keys()
        .filter(|key| virtual_key(key.label).is_some_and(is_down))
        .map(|key| key.index)
        .collect()
}

#[allow(unsafe_code)]
fn is_down(key: u16) -> bool {
    // SAFETY: takes a plain number and touches no memory of ours.
    let state = unsafe { GetAsyncKeyState(key.into()) };
    state < 0
}

/// Windows key code for a printed label, on a US layout.
fn virtual_key(label: &str) -> Option<u16> {
    if let [letter @ (b'A'..=b'Z' | b'0'..=b'9')] = label.as_bytes() {
        return Some((*letter).into());
    }
    if let Some(number) = label.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()) {
        return Some(VK_F1 + number - 1);
    }
    Some(match label {
        "Esc" => VK_ESCAPE,
        "`" => VK_OEM_3,
        "-" => VK_OEM_MINUS,
        "=" => VK_OEM_PLUS,
        "Backspace" => VK_BACK,
        "Tab" => VK_TAB,
        "[" => VK_OEM_4,
        "]" => VK_OEM_6,
        "\\" => VK_OEM_5,
        "Caps" => VK_CAPITAL,
        ";" => VK_OEM_1,
        "'" => VK_OEM_7,
        "Enter" => VK_RETURN,
        "Shift" => VK_LSHIFT,
        "," => VK_OEM_COMMA,
        "." => VK_OEM_PERIOD,
        "/" => VK_OEM_2,
        "Right Shift" => VK_RSHIFT,
        "Ctrl" => VK_LCONTROL,
        "Win" => VK_LWIN,
        "Alt" => VK_LMENU,
        "Space" => VK_SPACE,
        "Right Ctrl" => VK_RCONTROL,
        "Up" => VK_UP,
        "Down" => VK_DOWN,
        "Left" => VK_LEFT,
        "Right" => VK_RIGHT,
        "Del" => VK_DELETE,
        "PgUp" => VK_PRIOR,
        "PgDn" => VK_NEXT,
        "End" => VK_END,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn every_key_but_fn_has_its_own_code() {
        let missing: Vec<_> = keys()
            .filter(|key| virtual_key(key.label).is_none())
            .map(|key| key.label)
            .collect();
        assert_eq!(missing, ["Fn"]);
        let codes: BTreeSet<_> = keys().filter_map(|key| virtual_key(key.label)).collect();
        assert_eq!(codes.len(), 79);
    }
}
