use super::*;
use nsh_updater::sha256;
use serde_json::json;

const BEFORE: &str = "0.2.0";
const AFTER: &str = "0.2.1";
fn fixture() -> (serde_json::Value, Vec<u8>, Vec<u8>, Vec<u8>) {
    let base = vec![b'x'; 2048];
    let mut new = base.clone();
    new[100..105].copy_from_slice(b"hello");
    let mut patch = vec![];
    nsh_updater::delta::make(&base, &new, &mut patch).unwrap();
    (
        json!({
            "id": ID, "version": AFTER,
            "platforms": {"windows-x86_64": {
                "url": asset_url(AFTER,"mt.exe"), "size":new.len(), "sha256":sha256(&new),
                "deltas": [{"from": BEFORE, "url":asset_url(AFTER,"mt.exe.zst"),
                   "sha256":sha256(&patch), "size":patch.len(), "base":sha256(&base), "result":sha256(&new)}]
            }}
        }),
        base,
        new,
        patch,
    )
}

fn offer(doc: &serde_json::Value) -> Offer {
    parse(doc.to_string().as_bytes(), BEFORE, AFTER).unwrap()
}

#[test]
fn only_newer_stable_versions_from_the_expected_repo_and_platform() {
    assert_eq!(
        release("v0.2.0", "0.2.0-dev.0").unwrap().as_deref(),
        Some("0.2.0")
    );
    for v in ["v0.1.2", "v0.2.0"] {
        assert!(release(v, BEFORE).unwrap().is_none());
    }
    for v in [
        "v0.2.1-rc.1",
        "v0.2.1+meta",
        "v01.2.3",
        "0.3.0",
        "v1.2.3/mt.exe",
    ] {
        assert!(release(v, BEFORE).is_err());
    }
    let (doc, ..) = fixture();
    for (key, value) in [
        ("/id", json!("other")),
        ("/version", json!("0.2.2")),
        (
            "/platforms/windows-x86_64/url",
            json!("https://example.org/mt.exe"),
        ),
        ("/platforms/windows-x86_64/sha256", json!("1234")),
        ("/platforms/windows-x86_64/size", json!(MAX_EXE + 1)),
        ("/platforms", json!({})),
    ] {
        let mut bad = doc.clone();
        *bad.pointer_mut(key).unwrap() = value;
        assert!(parse(bad.to_string().as_bytes(), BEFORE, AFTER).is_err());
    }
    assert!(
        !parse(doc.to_string().as_bytes(), "0.1.9", AFTER)
            .unwrap()
            .has_patch()
    );
}

#[test]
fn api_manifest_mirror_requires_official_digest_and_stable_release() {
    let bytes = fixture().0.to_string().into_bytes();
    let mut entry = json!({"tag_name":"v0.2.1","draft":false,"prerelease":false,
       "assets":[{"name":"latest.json","browser_download_url":asset_url(AFTER,"latest.json"),
       "digest":format!("sha256:{}",sha256(&bytes)),"size":bytes.len()}]});
    let mut seen = vec![];
    let result = from_api(
        entry.to_string().as_bytes(),
        BEFORE,
        &mut |url, _, _| {
            seen.push(url.to_string());
            if url.starts_with("https://gh-proxy.com/") {
                Ok(bytes.clone())
            } else {
                Ok(vec![0; bytes.len()])
            }
        },
        &|| true,
    )
    .unwrap()
    .unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(result.version, AFTER);
    for key in ["draft", "prerelease"] {
        let mut bad = entry.clone();
        bad[key] = json!(true);
        assert!(
            from_api(
                bad.to_string().as_bytes(),
                BEFORE,
                &mut |_, _, _| panic!(),
                &|| true
            )
            .is_err()
        );
    }
    entry["assets"][0]["digest"] = json!(null);
    assert!(
        from_api(
            entry.to_string().as_bytes(),
            BEFORE,
            &mut |_, _, _| panic!(),
            &|| true
        )
        .is_err()
    );
}

#[test]
fn mirrors_reject_corrupt_content_and_restore_exact_binary() {
    let (doc, base, new, patch) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("便携 版.exe");
    fs::write(&path, &base).unwrap();
    let mut requests = vec![];
    let result = obtain(
        offer(&doc),
        &path,
        &mut |url, size, _| {
            assert_eq!(size, patch.len());
            requests.push(url.to_owned());
            match requests.len() {
                1 => Err("超时"),
                2 => Ok(vec![0; size]),
                _ => Ok(patch.clone()),
            }
        },
        &mut |_| true,
    )
    .unwrap();
    assert!(result.patched);
    assert_eq!(result.bytes, new);
    assert_eq!(result.source, "镜像 2");
    assert!(requests[2].starts_with("https://ghproxy.net/https://github.com/"));
    assert_eq!(fs::read(&path).unwrap(), base);
}

#[test]
fn mismatched_base_broken_patch_or_bad_result_fall_back_without_writing() {
    let (doc, base, new, patch) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mt.exe");
    for which in 0..4 {
        let mut offer = offer(&doc);
        let mut source = base.clone();
        let mut delta = patch.clone();
        if which == 0 {
            source[0] ^= 1;
        }
        if which == 1 {
            delta[0] ^= 1;
        }
        if which == 2 {
            delta[0] ^= 1;
            offer.patch.as_mut().unwrap().1.hash = sha256(&delta);
        }
        if which == 3 {
            delta.clear();
            nsh_updater::delta::make(&base, &vec![0; new.len() + 1], &mut delta).unwrap();
            let file = &mut offer.patch.as_mut().unwrap().1;
            file.hash = sha256(&delta);
            file.size = delta.len();
        }
        fs::write(&path, &source).unwrap();
        let result = obtain(
            offer,
            &path,
            &mut |url, _, _| {
                if url.ends_with(".zst") {
                    assert_ne!(which, 0);
                    Ok(delta.clone())
                } else {
                    Ok(new.clone())
                }
            },
            &mut |_| true,
        )
        .unwrap();
        assert!(!result.patched);
        assert_eq!(result.bytes, new);
        assert_eq!(fs::read(&path).unwrap(), source);
    }
}

#[test]
fn cancellation_or_bad_full_file_cannot_reach_install() {
    let (doc, base, ..) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mt.exe");
    fs::write(&path, &base).unwrap();
    assert!(obtain(offer(&doc), &path, &mut |_, _, _| panic!(), &mut |_| false).is_err());
    assert!(
        obtain(
            offer(&doc),
            &path,
            &mut |_, _, _| Ok(base.clone()),
            &mut |_| true
        )
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), base);
}

#[test]
#[ignore = "仅显式请求时访问正式版元数据，不下载程序"]
fn check_current_release_metadata() {
    match check(&|| true).unwrap() {
        None => println!("没有更新的正式版"),
        Some(offer) => println!("{}", offer.description()),
    }
}

#[test]
#[ignore = "从环境变量读取两份本机构建的程序，仅在内存中生成并验证补丁"]
fn local_exe_round_trip() {
    let path = std::env::var_os("MT_UPDATE_OLD_EXE").unwrap();
    let base = read_base(Path::new(&path)).unwrap();
    let new = read_base(Path::new(&std::env::var_os("MT_UPDATE_NEW_EXE").unwrap())).unwrap();
    let mut patch = Vec::new();
    nsh_updater::delta::make(&base, &new, &mut patch).unwrap();
    let new_hash = sha256(&new);
    let doc = json!({
        "id":ID,"version":AFTER, "platforms":{"windows-x86_64":{
            "url":asset_url(AFTER,"mt.exe"), "size":new.len(), "sha256":new_hash,
            "deltas":[{"from":BEFORE, "base":sha256(&base), "result":new_hash,
                "url":asset_url(AFTER,"mt.exe.zst"), "sha256":sha256(&patch), "size":patch.len()}]
        }}
    });
    let restored = obtain(
        offer(&doc),
        Path::new(&path),
        &mut |url, _, _| {
            assert!(url.ends_with("mt.exe.zst"));
            Ok(patch.clone())
        },
        &mut |_| true,
    )
    .unwrap();
    assert!(restored.patched && restored.bytes == new);
    println!(
        "old={} new={} patch={} sha256={}",
        base.len(),
        new.len(),
        patch.len(),
        restored.hash
    );
}
