use std::{env, fs, io, path::PathBuf};

const ICON: &str = "resources/logo.ico";

/// Reuse the large, transparent PNG frame without embedding the design
/// source or depending on the order of the images in the ICO file.
fn settings_logo(icon: &[u8]) -> Option<&[u8]> {
    let header = icon.get(..6)?;
    if header[..4] != [0, 0, 1, 0] {
        return None;
    }
    let count = u16::from_le_bytes([header[4], header[5]]) as usize;
    let end = 6 + count * 16;
    let (entries, _) = icon.get(6..end)?.as_chunks::<16>();
    entries.iter().find_map(|entry| {
        // A zero width or height in ICONDIRENTRY denotes 256 pixels.
        if entry[..2] != [0, 0] || entry[3] != 0 {
            return None;
        }
        let size = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
        let start = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
        let png = icon.get(start..start.checked_add(size)?)?;
        if start < end || !png.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
            return None;
        }
        let side = 256u32.to_be_bytes();
        (png.get(16..20)? == side
            && png.get(20..24)? == side
            && png.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82"))
        .then_some(png)
    })
}

fn main() -> io::Result<()> {
    if env::var_os("CARGO_CFG_WINDOWS").is_some() {
        println!("cargo::rerun-if-changed={ICON}");
        let icon = fs::read(ICON)?;
        let png = settings_logo(&icon).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "logo.ico 缺少有效的 256×256 PNG 图层",
            )
        })?;
        let out =
            PathBuf::from(env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("缺少 OUT_DIR"))?);
        fs::write(out.join("settings-logo.png"), png)?;
        winresource::WindowsResource::new()
            .set_icon(ICON)
            .set("ProductName", "MT")
            .set("FileDescription", "MT")
            .set("OriginalFilename", "mt.exe")
            .compile()?;
    }
    Ok(())
}
