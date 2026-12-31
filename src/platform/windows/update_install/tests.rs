//! Ordinary tests use inert file fixtures. Explicit integration tests at
//! the end of this file use only temporary copies and isolated data roots.
use super::*;

fn fixture(tag: u8) -> Vec<u8> {
    let mut bytes = vec![0u8; 256];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[60] = 64;
    bytes[64..70].copy_from_slice(b"PE\0\0\x64\x86");
    bytes[64 + 22] = 2;
    bytes[64 + 24..64 + 26].copy_from_slice(&[0x0b, 0x02]);
    bytes[64 + 92] = 2;
    bytes[255] = tag;
    bytes
}

#[test]
fn rejects_wrong_checksum_corrupt_headers_dll_and_non_x64() {
    let source = fixture(1);
    let hash = nsh_updater::sha256(&source);
    image::check(&source, &hash).unwrap();
    assert!(image::check(&fixture(2), &hash).is_err());
    for index in [0, 60, 64, 68, 64 + 22, 64 + 23, 64 + 24, 64 + 92] {
        let mut bytes = source.clone();
        bytes[index] ^= 0xff;
        assert!(image::check(&bytes, &nsh_updater::sha256(&bytes)).is_err());
    }
    assert!(image::check(&source[..63], &hash).is_err());
}

#[test]
fn helper_layout_requires_an_immediate_random_child_of_the_installation() {
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::Builder::new()
        .prefix(image::PREFIX)
        .rand_bytes(image::RANDOM)
        .tempdir_in(root.path())
        .unwrap();
    let helper = dir.path().join(HELPER);
    let exe = root.path().join("mt.exe");
    assert_eq!(image::staging(&helper, &exe).unwrap(), dir.path());
    for invalid in [
        root.path().join(HELPER),
        dir.path().join("other.exe"),
        root.path().join(".mt-update-short").join(HELPER),
    ] {
        assert!(image::staging(&invalid, &exe).is_err());
    }
    assert!(image::staging(&helper, &root.path().join("other.exe")).is_err());
    assert!(image::staging(&helper, &dir.path().join("mt.exe")).is_err());
}

#[test]
fn backup_is_create_only_and_linked_images_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join(BACKUP);
    image::write_new(&file, &fixture(1)).unwrap();
    assert!(image::write_new(&file, &fixture(2)).is_err());
    fs::hard_link(&file, root.path().join("other")).unwrap();
    assert!(image::open(&file).is_err());
    assert_eq!(fs::read(&file).unwrap(), fixture(1));
}

#[test]
fn isolated_replace_rolls_back_on_failure_and_never_overwrites_user_files() {
    for scenario in [
        "success",
        "corrupt",
        "occupied",
        "startup failed",
        "changed",
        "already updated",
    ] {
        let root = tempfile::Builder::new()
            .prefix("更新 测试 ")
            .tempdir()
            .unwrap();
        let dir = tempfile::tempdir_in(root.path()).unwrap();
        let installed = root.path().join("mt.exe");
        let prefs = root.path().join("settings.json");
        let backup = dir.path().join(BACKUP);
        let incoming = dir.path().join(DOWNLOAD);
        let (old, new) = (fixture(1), fixture(2));
        let (previous, expected) = (nsh_updater::sha256(&old), nsh_updater::sha256(&new));
        image::write_new(&prefs, b"preserve").unwrap();
        image::write_new(&backup, &old).unwrap();
        image::write_new(&installed, &old).unwrap();
        image::write_new(&incoming, &new).unwrap();
        if scenario == "corrupt" {
            fs::write(&incoming, b"broken").unwrap();
        }
        if scenario == "changed" {
            fs::write(&installed, b"unrelated").unwrap();
        }
        if scenario == "already updated" {
            fs::write(&installed, &new).unwrap();
        }
        let held = (scenario == "occupied").then(|| image::open(&installed).unwrap());
        let mut launches = Vec::new();
        let result = install(
            &installed,
            dir.path(),
            &previous,
            &expected,
            |hash, is_new| {
                image::verify(&installed, hash)?;
                launches.push(is_new);
                if scenario == "startup failed" && is_new {
                    return Err("test".into());
                }
                Ok(())
            },
        );
        drop(held);
        assert_eq!(result.is_ok(), scenario == "success", "{scenario}");
        assert_eq!(fs::read(&prefs).unwrap(), b"preserve");
        assert_eq!(fs::read(&backup).unwrap(), old);
        let actual = fs::read(&installed).unwrap();
        match scenario {
            "success" => {
                assert_eq!(actual, new);
                assert_eq!(launches, [true]);
            }
            "startup failed" => {
                assert_eq!(actual, old);
                assert_eq!(launches, [true, false]);
            }
            "changed" => {
                assert_eq!(actual, b"unrelated");
                assert!(launches.is_empty());
            }
            "already updated" => {
                assert_eq!(actual, new);
                assert!(launches.is_empty());
            }
            _ => {
                assert_eq!(actual, old);
                assert_eq!(launches, [false]);
            }
        }
    }
}

// Only libtest builds can re-enter this single explicitly ignored test.
// Every process runs a temporary copy of the test harness, never the product.
const RUNNER: &str = "platform::windows::update_install::tests::offline_process_update";
const ROLE: &str = "MT_PRIVATE_UPDATE_TEST_ROLE";
const ROOT: &str = "MT 离线更新 ";
const SUFFIX: &[u8] = b"offline-update-test-v2";

#[test]
#[ignore = "仅验证本地 Release 的隐藏 NSH 窗口就绪，临时数据目录禁用记录与更新"]
fn native_window_ready() {
    let me = image::current().unwrap();
    if me.file_name().unwrap() == HELPER {
        let root = fs::canonicalize(env::current_dir().unwrap()).unwrap();
        assert_eq!(
            root.parent().unwrap(),
            fs::canonicalize(env::temp_dir()).unwrap()
        );
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(ROOT)
        );
        let exe = root.join("mt.exe");
        let stage = image::staging(&me, &exe).unwrap();
        assert_eq!(
            fs::read(&me).unwrap(),
            fs::read(stage.join(BACKUP)).unwrap()
        );
        let mut child = start(&exe, &root, RESUME, &root).unwrap();
        let result = wait_for(&mut child, STARTED);
        if child.try_wait().unwrap().is_none() {
            let _ = Command::new("taskkill.exe")
                .arg("/PID")
                .arg(child.id().to_string())
                .status();
            for _ in 0..50 {
                if child.try_wait().unwrap().is_some() {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
            if child.try_wait().unwrap().is_none() {
                stop(&mut child);
            }
        }
        result.unwrap();
        return;
    }
    let root = tempfile::Builder::new().prefix(ROOT).tempdir().unwrap();
    let dir = root.path();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/mt.exe");
    fs::copy(source, dir.join("mt.exe")).unwrap();
    image::write_new(
        &dir.join("updates.json"),
        br#"{"version":1,"auto_check":false}"#,
    )
    .unwrap();
    image::write_new(
        &dir.join("clipboard-rust.json"),
        br#"{"enabled":false,"paused":true,"hotkey":"Ctrl+Alt+Shift+F9"}"#,
    )
    .unwrap();
    let launcher = serde_json::json!({"version":3,"state":{
        "catalog":{"groups":[{"id":1,"name":"测试","slots":vec![None::<u8>;24]}],"current":1,"shape":[4,6],"configured":[4,6],"next_id":2,"before_fit":null},
        "theme":"system","hover":"particles","opacity":95,"favicons":false,
        "activation":{"enabled":false,"hotkey":"Ctrl+Alt+Shift+F10","edge_enabled":false,
            "zones":[false,false,false,true,false,false,false,false],"every_screen":false,
            "suppress_fullscreen":true,"allowlist":[],"blocklist":[]}
    }});
    image::write_new(
        &dir.join("launcher-rust.json"),
        launcher.to_string().as_bytes(),
    )
    .unwrap();
    let stage = tempfile::Builder::new()
        .prefix(image::PREFIX)
        .rand_bytes(image::RANDOM)
        .tempdir_in(dir)
        .unwrap();
    let helper = stage.path().join(HELPER);
    fs::copy(&me, &helper).unwrap();
    fs::copy(&me, stage.path().join(BACKUP)).unwrap();
    let status = Command::new(helper)
        .current_dir(dir)
        .args([
            "--ignored",
            "--exact",
            "platform::windows::update_install::tests::native_window_ready",
            "--nocapture",
        ])
        .status()
        .unwrap();
    assert!(status.success());
}

pub(super) fn in_fixture() -> bool {
    env::var_os(ROLE).is_some()
}

fn fixture_command(command: &mut Command, role: &str) {
    command
        .args(["--ignored", "--exact", RUNNER, "--nocapture"])
        .env(ROLE, role);
}

pub(super) fn spawn(command: &mut Command, mode: &str, data: &Path) -> io::Result<Child> {
    assert_eq!(
        fs::canonicalize(data)?,
        fs::canonicalize(env::current_dir()?)?
    );
    fixture_command(command, mode);
    let mut child = command.stderr(Stdio::inherit()).spawn()?;
    // Discard libtest's banner only. Production packets still go through
    // wait_for(), including the same timeout and live process checks.
    let pipe = child.stdout.as_mut().unwrap();
    for _ in 0..1024 {
        let mut byte = [0];
        pipe.read_exact(&mut byte)?;
        if byte[0] == 0x1e {
            return Ok(child);
        }
    }
    Err(io::Error::other("unexpected test runner output"))
}

fn mock_panels() {
    use windows_sys::{
        Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
        },
        core::w,
    };
    // SAFETY: no WS_VISIBLE, dimensions, activation, input, hooks or app
    // state. The two hidden STATIC windows only answer the WM_NULL probe.
    unsafe {
        let windows = [w!("启动面板 - MT"), w!("剪贴板 - MT")].map(|name| {
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                name,
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            hwnd
        });
        let ready = announce_once().unwrap();
        assert!(announce_once().is_none());
        while !ready.is_finished() {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
            thread::sleep(Duration::from_millis(8));
        }
        ready.join().unwrap();
        for hwnd in windows {
            DestroyWindow(hwnd);
        }
    }
}

fn subprocess(role: &str) -> ! {
    let root = fs::canonicalize(env::current_dir().unwrap()).unwrap();
    assert_eq!(
        root.parent().unwrap(),
        fs::canonicalize(env::temp_dir()).unwrap()
    );
    assert!(
        root.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with(ROOT)
    );
    let me = image::current().unwrap();
    let host = root.join("mt.exe");
    let scenario = fs::read_to_string(root.join("scenario")).unwrap();
    if role == INSTALL {
        image::staging(&me, &host).unwrap();
    } else {
        assert_eq!(me, host);
    }
    if role != "host" {
        signal(&[0x1e]).unwrap();
    }
    match role {
        "host" => {
            let mut candidate = fs::read(&me).unwrap();
            candidate.extend_from_slice(SUFFIX);
            let data = crate::data::root().unwrap();
            assert_eq!(fs::canonicalize(&data).unwrap(), root);
            begin(&candidate, &nsh_updater::sha256(&candidate), &data).unwrap();
            if scenario == "abort" {
                std::process::exit(21);
            }
        }
        INSTALL => {
            let result = helper(&root);
            assert_eq!(result.is_ok(), scenario == "success", "{result:?}");
            image::write_new(&root.join("helper.done"), b"ok").unwrap();
            if result.is_err() {
                std::process::exit(1);
            }
        }
        RESUME => {
            let new = fs::read(&me).unwrap().ends_with(SUFFIX);
            if new && scenario == "rollback" {
                std::process::exit(22);
            }
            assert_eq!(new, scenario == "success");
            mock_panels();
            image::write_new(&root.join("resumed.done"), b"ok").unwrap();
        }
        _ => panic!(),
    }
    std::process::exit(0);
}

#[test]
#[ignore = "explicit isolated Win32 updater handoff, hidden test windows only"]
fn offline_process_update() {
    if let Ok(role) = env::var(ROLE) {
        subprocess(&role);
    }
    let original = env::current_exe().unwrap();
    let old = fs::read(&original).unwrap();
    for scenario in ["success", "rollback", "abort"] {
        let root = tempfile::Builder::new().prefix(ROOT).tempdir().unwrap();
        let dir = root.path();
        let host = dir.join("mt.exe");
        image::write_new(&host, &old).unwrap();
        image::write_new(&dir.join("settings.json"), b"{}").unwrap();
        image::write_new(&dir.join("scenario"), scenario.as_bytes()).unwrap();
        let mut command = Command::new(&host);
        fixture_command(&mut command, "host");
        let status = command.current_dir(dir).status().unwrap();
        assert_eq!(
            status.code(),
            Some(if scenario == "abort" { 21 } else { 0 })
        );
        let start = Instant::now();
        while !dir.join("helper.done").exists()
            || (scenario != "abort" && !dir.join("resumed.done").exists())
        {
            assert!(
                start.elapsed() < TIMEOUT * 2,
                "fixture timed out in {scenario}"
            );
            thread::sleep(Duration::from_millis(100));
        }
        let transaction = fs::read_dir(dir)
            .unwrap()
            .filter_map(|v| v.ok())
            .map(|v| v.path())
            .find(|v| v.is_dir())
            .unwrap();
        assert_eq!(fs::read(dir.join("settings.json")).unwrap(), b"{}");
        assert!(fs::read(transaction.join(BACKUP)).unwrap() == old);
        assert_eq!(
            transaction.join("failure.txt").exists(),
            scenario != "success"
        );
        let actual = fs::read(host).unwrap();
        if scenario != "abort" {
            assert!(!transaction.join(HELPER).exists());
        }
        if scenario == "success" {
            assert!(actual.ends_with(SUFFIX));
        } else {
            assert!(actual == old);
        }
        eprintln!("isolated process update {scenario}: ok");
    }
}
