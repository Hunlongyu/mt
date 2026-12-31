//! Build the Windows release feed from the exact EXE bytes being uploaded.
//! The optional reference comes from the GitHub API, never from a mirror.
#[cfg(not(windows))]
fn main() {
    eprintln!("请在 Windows x64 上生成 MT 更新清单");
    std::process::exit(1);
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (dist, base) = match args.as_slice() {
        [dist] => (dist, None),
        [dist, version, path, digest] => (
            dist,
            Some((version.as_str(), path.as_str(), digest.as_str())),
        ),
        _ => return Err("参数应为 dist [上一版本号 上一版程序路径 SHA256]".into()),
    };
    windows::generate(dist.as_ref(), env!("CARGO_PKG_VERSION"), base)
}

#[cfg(windows)]
mod windows {
    use nsh_updater::{Asset, Delta, MANIFEST, Manifest, delta, platform, sha256};
    use std::{error::Error, fs, io, path::Path};

    type Result<T> = std::result::Result<T, Box<dyn Error>>;

    const LIMIT: u64 = 128 * 1024 * 1024;
    const RELEASES: &str = "https://github.com/Hunlongyu/mt/releases/download";
    const PATCH: &str = "mt.exe.zst";

    fn stable(version: &str) -> Option<[u64; 3]> {
        let mut parts = version.split('.');
        let mut numbers = [0; 3];
        for number in &mut numbers {
            let part = parts.next()?;
            *number = part.parse().ok()?;
            if part != number.to_string() {
                return None;
            }
        }
        parts.next().is_none().then_some(numbers)
    }

    fn exe(path: &Path) -> Result<Vec<u8>> {
        let metadata = path.metadata()?;
        if !metadata.is_file() || !(1..=LIMIT).contains(&metadata.len()) {
            return Err("程序大小须为 1 字节至 128 MiB".into());
        }
        Ok(fs::read(path)?)
    }

    fn patch(
        from: &str,
        old: &[u8],
        new: &[u8],
        url: &str,
        result: &str,
    ) -> Result<Option<(Delta, Vec<u8>)>> {
        let mut bytes = Vec::new();
        delta::make(old, new, &mut bytes)?;
        if bytes.len() >= new.len() {
            return Ok(None);
        }
        // Exercise the same raw-EXE reconstruction as MT, without running
        // either program or writing the reconstructed binary to disk.
        delta::apply(old, bytes.as_slice(), io::sink(), result)?;
        let mut entry = Delta::default();
        entry.from = from.into();
        entry.base = sha256(old);
        entry.url = format!("{url}/{PATCH}");
        entry.sha256 = sha256(&bytes);
        entry.size = bytes.len() as u64;
        entry.result = result.into();
        Ok(Some((entry, bytes)))
    }

    pub(super) fn generate(
        dist: &Path,
        version: &str,
        base: Option<(&str, &str, &str)>,
    ) -> Result<()> {
        let current = stable(version).ok_or("仅三段正式版本可生成更新清单")?;
        if platform() != "windows-x86_64" {
            return Err("仅支持 Windows x64".into());
        }
        if dist.join(MANIFEST).try_exists()? || dist.join(PATCH).try_exists()? {
            return Err("输出目录已有更新清单或补丁，请使用独立目录".into());
        }
        let new = exe(&dist.join("mt.exe"))?;
        let result = sha256(&new);
        let url = format!("{RELEASES}/v{version}");
        let mut asset = Asset::default();
        asset.url = format!("{url}/mt.exe");
        asset.size = Some(new.len() as u64);
        asset.sha256 = Some(result.clone());
        if let Some((from, path, digest)) = base {
            if let Some(old) = stable(from)
                .filter(|&v| v < current)
                .and_then(|_| exe(Path::new(path)).ok())
                .filter(|old| sha256(old) == digest)
            {
                if let Some((entry, bytes)) = patch(from, &old, &new, &url, &result)? {
                    fs::write(dist.join(PATCH), bytes)?;
                    asset.deltas.push(entry);
                }
            } else {
                eprintln!("上一版程序不可用或校验不符，仅提供完整程序");
            }
        }
        let mut manifest = Manifest::default();
        manifest.id = "dev.hly.com.mt".into();
        manifest.version = version.into();
        manifest.platforms.insert(platform(), asset);
        fs::write(dist.join(MANIFEST), serde_json::to_vec_pretty(&manifest)?)?;
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_canonical_stable_versions_enter_the_feed() {
            for version in [
                "v1.2.3",
                "1.2",
                "1.2.3.0",
                "01.2.3",
                "0.2.0-rc.1",
                "1.2.3+1",
                "1.+2.0",
            ] {
                assert!(stable(version).is_none());
            }
            assert!(stable("0.10.0") > stable("0.9.9"));
        }

        #[test]
        fn nsh_client_applies_the_uploaded_patch_to_raw_exe_bytes() {
            let dir = tempfile::tempdir().unwrap();
            let dist = dir.path();
            let old = vec![0x31; 16384];
            let mut new = old.clone();
            new[1000] = 0x32;
            let reference = dist.join("previous.exe");
            fs::write(&reference, &old).unwrap();
            fs::write(dist.join("mt.exe"), &new).unwrap();
            generate(
                dist,
                "0.10.0",
                Some(("0.9.0", reference.to_str().unwrap(), &sha256(&old))),
            )
            .unwrap();
            let data = fs::read(dist.join(MANIFEST)).unwrap();
            let config = nsh_updater::Config::parse(
                br#"{"id":"dev.hly.com.mt","version":"0.9.0","github":"Hunlongyu/mt"}"#,
            )
            .unwrap();
            let update = config.check(&data, None, &platform()).unwrap().unwrap();
            assert_eq!(update.version, "0.10.0");
            assert_eq!(update.url, format!("{RELEASES}/v0.10.0/mt.exe"));
            assert_eq!(update.size, Some(new.len() as u64));
            assert_eq!(update.sha256, Some(sha256(&new)));
            let delta = update.delta.unwrap();
            let patch = fs::read(dist.join(PATCH)).unwrap();
            assert_eq!(delta.url, format!("{RELEASES}/v0.10.0/mt.exe.zst"));
            assert_eq!(delta.from, "0.9.0");
            assert_eq!(delta.base, sha256(&old));
            assert_eq!(delta.result, sha256(&new));
            assert_eq!(delta.sha256, sha256(&patch));
            assert_eq!(delta.size, patch.len() as u64);
            assert!(patch.len() < new.len());
            let mut applied = Vec::new();
            delta::apply(&old, patch.as_slice(), &mut applied, &delta.result).unwrap();
            assert_eq!(applied, new);
        }

        #[test]
        fn missing_invalid_and_non_older_bases_only_offer_full_downloads() {
            let dir = tempfile::tempdir().unwrap();
            let old = dir.path().join("previous.exe");
            let previous = old.to_str().unwrap();
            let bytes = vec![0x31; 16384];
            fs::write(&old, &bytes).unwrap();
            let hash = sha256(&bytes);
            for base in [
                None,
                Some(("0.9.0", previous, "incorrect")),
                Some(("0.9.0-rc", previous, hash.as_str())),
                Some(("1.1.0", previous, hash.as_str())),
                Some(("1.0.0", previous, hash.as_str())),
            ] {
                let dist = tempfile::tempdir().unwrap();
                fs::write(dist.path().join("mt.exe"), &bytes).unwrap();
                generate(dist.path(), "1.0.0", base).unwrap();
                let data = fs::read(dist.path().join(MANIFEST)).unwrap();
                let doc: Manifest = serde_json::from_slice(&data).unwrap();
                assert_eq!(doc.id, "dev.hly.com.mt");
                assert_eq!(doc.platforms[&platform()].sha256.as_ref(), Some(&hash));
                assert!(doc.platforms[&platform()].deltas.is_empty());
                assert!(!dist.path().join(PATCH).exists());
            }
            assert!(
                patch("0.9.0", b"a", b"b", RELEASES, &sha256(b"b"))
                    .unwrap()
                    .is_none()
            );
        }
    }
}
