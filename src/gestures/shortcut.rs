//! A gesture sends one chord, never a sequence or a shell command.
use windows::Win32::UI::Input::KeyboardAndMouse::{self as key, VIRTUAL_KEY};

const MODIFIERS: [(&str, VIRTUAL_KEY); 4] = [
    ("Ctrl", key::VK_CONTROL),
    ("Alt", key::VK_MENU),
    ("Shift", key::VK_SHIFT),
    ("Win", key::VK_LWIN),
];
const KEYS: &[(&str, VIRTUAL_KEY)] = &[
    ("Enter", key::VK_RETURN),
    ("Esc", key::VK_ESCAPE),
    ("Space", key::VK_SPACE),
    ("Tab", key::VK_TAB),
    ("Backspace", key::VK_BACK),
    ("Delete", key::VK_DELETE),
    ("Insert", key::VK_INSERT),
    ("Home", key::VK_HOME),
    ("End", key::VK_END),
    ("PageUp", key::VK_PRIOR),
    ("PageDown", key::VK_NEXT),
    ("Up", key::VK_UP),
    ("Down", key::VK_DOWN),
    ("Left", key::VK_LEFT),
    ("Right", key::VK_RIGHT),
    ("-", key::VK_OEM_MINUS),
    ("=", key::VK_OEM_PLUS),
    (",", key::VK_OEM_COMMA),
    (".", key::VK_OEM_PERIOD),
    ("/", key::VK_OEM_2),
    ("[", key::VK_OEM_4),
    ("]", key::VK_OEM_6),
];

fn main_key(name: &str) -> Option<(String, VIRTUAL_KEY)> {
    let name = name.trim().to_ascii_uppercase();
    if name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric() {
        let vk = VIRTUAL_KEY(u16::from(name.as_bytes()[0]));
        return Some((name, vk));
    }
    if let Some(n) = name
        .strip_prefix('F')
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|n| (1..=24).contains(n))
    {
        return Some((format!("F{n}"), VIRTUAL_KEY(key::VK_F1.0 + n - 1)));
    }
    let alias = match name.as_str() {
        "DEL" => "Delete",
        "INS" => "Insert",
        "RETURN" => "Enter",
        "ESCAPE" => "Esc",
        "PGUP" => "PageUp",
        "PGDN" => "PageDown",
        "ARROWUP" => "Up",
        "ARROWDOWN" => "Down",
        "ARROWLEFT" => "Left",
        "ARROWRIGHT" => "Right",
        other => other,
    };
    KEYS.iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(alias))
        .map(|(name, vk)| (name.to_string(), *vk))
}

fn parse(value: &str) -> Result<(String, Vec<VIRTUAL_KEY>), &'static str> {
    let mut parts = value.split('+').map(str::trim);
    let (name, key) = main_key(parts.next_back().unwrap_or_default())
        .ok_or("需要一个字母、数字、功能键或导航编辑键")?;
    let mut held = [false; 4];
    for part in parts {
        let i = MODIFIERS
            .iter()
            .position(|(m, _)| m.eq_ignore_ascii_case(part))
            .ok_or("组合键仅支持 Ctrl、Alt、Shift 和 Win")?;
        if held[i] {
            return Err("修饰键不能重复");
        }
        held[i] = true;
    }
    if (held[0] && held[1] && key == key::VK_DELETE) || (held[3] && name == "L") {
        return Err("该系统保留快捷键不能用于手势");
    }
    let mut label = String::new();
    let mut keys = Vec::with_capacity(5);
    for ((modifier, vk), used) in MODIFIERS.into_iter().zip(held) {
        if used {
            label.push_str(modifier);
            label.push('+');
            keys.push(vk);
        }
    }
    label.push_str(&name);
    keys.push(key);
    Ok((label, keys))
}

pub fn normalize(value: &str) -> Result<String, &'static str> {
    parse(value).map(|v| v.0)
}
pub fn keys(value: &str) -> Result<Vec<VIRTUAL_KEY>, &'static str> {
    parse(value).map(|v| v.1)
}

pub(super) fn sensitive(value: &str) -> bool {
    value.ends_with("Delete") || matches!(value, "Ctrl+W" | "Ctrl+Shift+W" | "Alt+F4" | "Ctrl+F4")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_one_chord_and_canonicalizes_names() {
        assert_eq!(normalize(" shift + ctrl+t ").unwrap(), "Ctrl+Shift+T");
        assert_eq!(keys("alt+Left").unwrap(), vec![key::VK_MENU, key::VK_LEFT]);
        assert_eq!(keys("F24").unwrap(), vec![key::VK_F24]);
        assert_eq!(normalize("del").unwrap(), "Delete");
        for invalid in [
            "",
            "Ctrl",
            "A+B",
            "Ctrl+Ctrl+C",
            "Win+L",
            "Ctrl+Alt+Delete",
            "F25",
            "Ctrl+K,Ctrl+B",
            "Ctrl++",
        ] {
            assert!(normalize(invalid).is_err(), "{invalid}");
        }
    }
}
