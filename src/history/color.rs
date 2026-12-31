//! Short, copied colour tokens only. Packed as CSS RRGGBBAA.
fn identifier(ch: u8) -> bool {
    ch.is_ascii_alphanumeric() || ch == b'_'
}

pub(super) fn swatch(text: &str) -> Option<u32> {
    if text.len() > 96 || text.encode_utf16().count() > 32 {
        return None;
    }
    let bytes = text.as_bytes();
    for (i, &ch) in bytes.iter().enumerate() {
        if i > 0 && (bytes[i - 1] == b'#' || identifier(bytes[i - 1])) {
            continue;
        }
        if matches!(ch, b'r' | b'R')
            && let Some(color) = functional(&text[i..])
        {
            return Some(color);
        }
        let hash = ch == b'#';
        if !hash && !ch.is_ascii_hexdigit() {
            continue;
        }
        let begin = i + usize::from(hash);
        let len = bytes[begin..]
            .iter()
            .take_while(|b| b.is_ascii_hexdigit())
            .count();
        if bytes.get(begin + len).is_some_and(|&ch| identifier(ch)) {
            continue;
        }
        let token = &text[begin..begin + len];
        let color = match len {
            3 | 4 if hash => token.bytes().fold(0u32, |value, ch| {
                let digit = (ch as char).to_digit(16).expect("checked hex digit");
                (value << 8) | (digit * 17)
            }),
            6 | 8 => u32::from_str_radix(token, 16).ok()?,
            _ => continue,
        };
        return Some(if len == 3 || len == 6 {
            (color << 8) | 0xff
        } else {
            color
        });
    }
    None
}

fn functional(s: &str) -> Option<u32> {
    let (name, args) = s.split_once('(')?;
    if !(name.eq_ignore_ascii_case("rgb") || name.eq_ignore_ascii_case("rgba")) {
        return None;
    }
    let (values, tail) = args.split_once(')')?;
    if tail.as_bytes().first().is_some_and(|&ch| identifier(ch)) {
        return None;
    }
    let mut parts = values.split(',').map(str::trim);
    let mut rgb = 0u32;
    for _ in 0..3 {
        let v = parts.next()?;
        if v.len() > 3 || !v.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        rgb = (rgb << 8) | u32::from(v.parse::<u8>().ok()?);
    }
    let alpha = match parts.next() {
        None => 255,
        Some(a) if a.bytes().all(|b| b == b'.' || b.is_ascii_digit()) && !a.ends_with('.') => {
            (a.parse::<f64>().ok()?.clamp(0.0, 1.0) * 255.0).round() as u32
        }
        _ => return None,
    };
    parts.next().is_none().then_some((rgb << 8) | alpha)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expands_css_tokens_including_alpha() {
        for (token, expected) in [
            ("#fA2", 0xffaa22ff),
            ("#0f84", 0x00ff8844),
            ("#fFaA00", 0xffaa00ff),
            ("#00112233", 0x00112233),
            ("a0b1c2", 0xa0b1c2ff),
            ("112233ff", 0x112233ff),
            ("rgb(0, 12, 255)", 0x000cffff),
            ("rGbA(255, 3, 7,.5)", 0xff030780),
            ("color: #1A22bb;", 0x1a22bbff),
            ("背景：#bbb 和 #abc", 0xbbbbbbff),
            ("#ABC rgba(1,2,3,0)", 0xaabbccff),
            ("rgba(55,66,77,0)", 0x37424d00),
        ] {
            assert_eq!(swatch(token), Some(expected), "{token}");
        }
    }
    #[test]
    fn excludes_partial_tokens() {
        for s in [
            "#abcz",
            "#fffXYZ",
            "preRGB(1,2,3)",
            "rgba(1,2,3,.5)xyz",
            "tag_abcdef",
            "#abc_id",
            "ref#ffcccc",
        ] {
            assert_eq!(swatch(s), None, "{s}");
        }
        assert_eq!(swatch("#abcz 后面 #09f"), Some(0x0099ffff));
    }

    #[test]
    fn ignores_malformed_or_embedded_text() {
        for s in [
            "#",
            "",
            "rgb(256, 2, 3)",
            "rgba(0,1,2,..7)",
            "rgba(1,2,3,4,5)",
            "rgb(1,2)",
            "#fff00",
            "#abcabcabc",
            "123456z",
            "xyABCDEF",
            "#f00 in a much longer copied paragraph",
            "汉字汉字汉字汉字汉字汉字汉字汉字汉字汉字汉字汉字汉字汉字汉字#FFF",
        ] {
            assert_eq!(swatch(s), None, "{s}");
        }
    }
}
