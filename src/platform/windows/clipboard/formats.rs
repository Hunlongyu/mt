//! Data conversions independent of window handles or clipboard locks.
pub(super) const MAX_TEXT: usize = 1_000_000;
pub(super) const MAX_HTML: usize = 4_000_000;
pub(super) const MAX_EXTRA: usize = 16 * 1024 * 1024;
pub(super) const MAX_FORMATS: usize = 64;
pub(super) const MAX_DROP: usize = 8_004_096;
const INVALID_FILES: &str = "剪贴板文件列表无效或超限";

pub(super) fn unicode(bytes: &[u8]) -> Result<String, String> {
    let words: Vec<_> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .take_while(|&word| word != 0)
        .collect();
    if words.len() > MAX_TEXT {
        return Err("文本长度超过限制".into());
    }
    Ok(String::from_utf16_lossy(&words))
}

pub(super) fn wide(text: &str) -> Result<Vec<u8>, String> {
    if text.contains('\0') || text.encode_utf16().count() > MAX_TEXT {
        return Err("文本无效或长度超过限制".into());
    }
    Ok(text
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect())
}

pub(super) fn drop_files(files: &[String]) -> Result<Vec<u8>, String> {
    if files.is_empty() || files.len() > 1000 {
        return Err(INVALID_FILES.into());
    }
    // DROPFILES is 20 bytes, followed by a doubly terminated UTF-16 list.
    let mut data = vec![0; 20];
    data[0] = 20;
    data[16] = 1; // fWide
    let mut remaining = 4_000_000;
    for path in files {
        let len = path.encode_utf16().count();
        if len == 0 || len > remaining || path.contains(['\0', '\n', '\r']) {
            return Err(INVALID_FILES.into());
        }
        remaining -= len;
        data.extend(path.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    }
    data.extend([0, 0]);
    Ok(data)
}

fn ansi_paths(raw: &[u8]) -> Result<Vec<u16>, String> {
    use windows_sys::Win32::Globalization::{CP_ACP, MB_ERR_INVALID_CHARS, MultiByteToWideChar};
    let end = raw
        .windows(2)
        .position(|pair| pair == [0, 0])
        .ok_or(INVALID_FILES)?
        + 2;
    let mut words = vec![0u16; end];
    // SAFETY: end is bounded by the DROPFILES buffer. Pass the explicit
    // byte count to preserve all embedded terminators in this ANSI list.
    let count = unsafe {
        MultiByteToWideChar(
            CP_ACP,
            MB_ERR_INVALID_CHARS,
            raw.as_ptr(),
            end as i32,
            words.as_mut_ptr(),
            end as i32,
        )
    };
    if count <= 0 {
        return Err(INVALID_FILES.into());
    }
    words.truncate(count as usize);
    Ok(words)
}

pub(super) fn file_paths(bytes: &[u8]) -> Result<Vec<String>, String> {
    // DROPFILES uses a byte offset, not necessarily the header size. Walk
    // the copied buffer once, requiring the final extra NUL within bounds.
    if !(20..=MAX_DROP).contains(&bytes.len()) {
        return Err(INVALID_FILES.into());
    }
    let offset = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
    if offset < 20 {
        return Err(INVALID_FILES.into());
    }
    let raw = bytes.get(offset..).ok_or(INVALID_FILES)?;
    let words = if bytes[16..20] == [0; 4] {
        ansi_paths(raw)?
    } else {
        raw.as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .collect()
    };
    let mut files = Vec::new();
    let mut left = 4_000_000;
    let mut rest = &words[..];
    while rest.first() != Some(&0) {
        let len = rest
            .iter()
            .position(|&word| word == 0)
            .ok_or(INVALID_FILES)?;
        if len > left || files.len() == 1000 {
            return Err(INVALID_FILES.into());
        }
        let file = String::from_utf16(&rest[..len]).map_err(|_| INVALID_FILES)?;
        if file.contains(['\n', '\r']) {
            return Err(INVALID_FILES.into());
        }
        files.push(file);
        rest = &rest[len + 1..];
        left -= len;
    }
    if files.is_empty() {
        return Err(INVALID_FILES.into());
    }
    Ok(files)
}

// Prefer known serialized formats. OLE identities, process-local pointers,
// shell transfer flags (especially "move"), and monitoring markers must
// never be persisted as replayable application data.
pub(super) fn portable(name: &str) -> bool {
    if name.is_empty() || name.encode_utf16().count() > 255 || name.chars().any(char::is_control) {
        return false;
    }
    let key = name.to_ascii_lowercase();
    if matches!(
        key.as_str(),
        "rich text format"
            | "rich text format without objects"
            | "csv"
            | "xml spreadsheet"
            | "biff8"
            | "biff5"
            | "vscode-editor-data"
    ) {
        return true;
    }
    (key.starts_with("application/") || key.starts_with("text/"))
        && !matches!(key.as_str(), "text/plain" | "text/html" | "text/uri-list")
        && ![
            "application/x-qt-",
            "application/x-mt-",
            "ole private data",
            "dataobject",
            "ownerlink",
            "objectlink",
            "link source",
            "dropeffect",
            "paste succeeded",
            "excludeclipboardcontentfrommonitorprocessing",
            "canincludeinclipboardhistory",
            "canuploadtocloudclipboard",
        ]
        .iter()
        .any(|word| key.contains(word))
}

pub(super) fn html_bytes(bytes: &[u8]) -> Result<&[u8], String> {
    let data = &bytes[..bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len())];
    if data.len() > MAX_HTML || std::str::from_utf8(data).is_err() {
        return Err("富文本无效或长度超过限制".into());
    }
    Ok(data)
}

// Preserve CF_HTML offsets and source URL from system captures. For bare
// UTF-8 fragments, supply byte offsets on export (not UTF-16 or char counts).
pub(super) fn cf_html(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let bytes = html_bytes(bytes)?;
    if bytes.starts_with(b"Version:") {
        return Ok([bytes, &[0]].concat());
    }
    let before = b"<html><body><!--StartFragment-->";
    let after = b"<!--EndFragment--></body></html>";
    let header = |start: usize| {
        let a = start + before.len();
        let b = a + bytes.len();
        let end = b + after.len();
        format!(
            "Version:1.0\r\nStartHTML:{start:010}\r\nEndHTML:{end:010}\r\nStartFragment:{a:010}\r\nEndFragment:{b:010}\r\n"
        )
    };
    let head = header(header(0).len());
    let result = [head.as_bytes(), before, bytes, after, &[0]].concat();
    if result.len() > MAX_HTML + 1 {
        return Err("富文本长度超过限制".into());
    }
    Ok(result)
}

// Only needed when an app supplies HTML without its usual Unicode fallback.
// Extract the fragment as inert text. Never render, load links or run scripts.
pub(super) fn plain_html(bytes: &[u8]) -> Result<String, String> {
    let raw = std::str::from_utf8(bytes).map_err(|_| "富文本编码无效")?;
    let fragment = raw
        .split_once("<!--StartFragment-->")
        .map(|(_, s)| s)
        .or_else(|| raw.find('<').map(|i| &raw[i..]))
        .unwrap_or(raw);
    let mut rest = fragment.split("<!--EndFragment-->").next().unwrap_or("");
    let mut text = String::new();
    while !rest.is_empty() {
        let (chunk, tag) = rest.split_once('<').unwrap_or((rest, ""));
        text.push_str(chunk);
        let Some((tag, tail)) = tag.split_once('>') else {
            break;
        };
        rest = tail;
        let name = tag
            .split_ascii_whitespace()
            .next()
            .unwrap_or("")
            .trim_end_matches('/')
            .to_ascii_lowercase();
        if matches!(name.as_str(), "style" | "script" | "head") {
            rest = rest
                .split_once(&format!("</{name}>"))
                .map_or("", |(_, s)| s);
        } else if matches!(name.as_str(), "br" | "/p" | "/li" | "/tr" | "/div") {
            text.push('\n');
        }
    }
    for (encoded, decoded) in [
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&amp;", "&"),
    ] {
        text = text.replace(encoded, decoded);
    }
    if text.encode_utf16().count() > MAX_TEXT {
        return Err("富文本中的文本超过限制".into());
    }
    Ok(text.trim_end_matches('\n').into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_are_bytes_and_existing_headers_round_trip() {
        let html = "<b>你好🦀</b><br>&lt;ok&gt;";
        let bytes = cf_html(html.as_bytes()).unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        let offset = |key: &str| {
            text.lines()
                .find_map(|s| s.strip_prefix(key))
                .unwrap()
                .parse::<usize>()
                .unwrap()
        };
        assert_eq!(
            &text[offset("StartFragment:")..offset("EndFragment:")],
            html
        );
        assert_eq!(offset("EndHTML:"), bytes.len() - 1);
        assert_eq!(plain_html(&bytes).unwrap(), "你好🦀\n<ok>");
        assert_eq!(cf_html(&bytes).unwrap(), bytes);
    }

    #[test]
    fn reject_unbounded_paths_and_embedded_terminators() {
        let paths = drop_files(&["a".into(), "字".into()]).unwrap();
        assert_eq!(&paths[20..], &[97, 0, 0, 0, 87, 91, 0, 0, 0, 0]);
        assert_eq!(file_paths(&paths).unwrap(), ["a", "字"]);
        assert!(file_paths(&paths[..paths.len() - 2]).is_err());
        assert!(drop_files(&["a\0b".into()]).is_err());
        assert!(drop_files(&vec!["a".into(); 1001]).is_err());
        assert!(wide("a\0b").is_err());
        assert!(wide(&"🦀".repeat(MAX_TEXT / 2 + 1)).is_err());
        assert_eq!(unicode(&wide("字🦀").unwrap()).unwrap(), "字🦀");
    }

    #[test]
    fn legacy_ansi_file_lists_require_valid_offset_and_terminators() {
        let mut bytes = vec![0; 24];
        bytes[0] = 24;
        bytes.extend(b"D:\\name.txt\0D:\\a b.png\0");
        assert!(file_paths(&bytes).is_err());
        bytes.push(0);
        assert_eq!(file_paths(&bytes).unwrap(), [r"D:\name.txt", r"D:\a b.png"]);
        bytes[0] = 4;
        assert!(file_paths(&bytes).is_err());
        bytes[0] = 255;
        assert!(file_paths(&bytes).is_err());
    }

    #[test]
    fn allow_serialized_formats_only() {
        for name in [
            "Rich Text Format",
            "application/json",
            "text/markdown",
            "CSV",
        ] {
            assert!(portable(name));
        }
        for name in [
            "ObjectLink",
            "Preferred DropEffect",
            "HTML Format",
            "FileGroupDescriptorW",
            "application/x-qt-windows-mime",
            "text/plain",
            "application/x-mt-private",
            "text/a\0b",
            "application/CanIncludeInClipboardHistory",
        ] {
            assert!(!portable(name), "{name}");
        }
    }
}
