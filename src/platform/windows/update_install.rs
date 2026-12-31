//! Single-file, same-user update handoff. There is no install path argument,
//! detached updater service, elevation, or executable supplied by the network
//! acting as the installer. Only a verified copy of *this* MT may replace it.
mod image;
mod peer;
#[cfg(test)]
mod tests;

use image::{BACKUP, DOWNLOAD, HELPER, INVALID};
use peer::{Logon, Parent};
use std::{
    env, fs,
    io::{self, Read, Write},
    os::windows::io::AsRawHandle,
    path::{Path, absolute},
    process::{Child, Command, ExitCode, Stdio},
    ptr::null_mut,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Pipes::PeekNamedPipe;

type Result<T> = std::result::Result<T, String>;
const INSTALL: &str = "--mt-update-helper";
const RESUME: &str = "--mt-update-resume";
const VALIDATED: &[u8] = b"MT:verified";
const COMMIT: &[u8] = b"MT:commit";
const STARTED: &[u8] = b"MT:started";
const TIMEOUT: Duration = Duration::from_secs(60);

/// Called on a worker after the user accepts the verified release. On Ok
/// the caller must request an ordinary, successful shutdown of this MT.
pub(crate) fn begin(exe: &[u8], sha256: &str, data_dir: &Path) -> Result<()> {
    Logon::current()?;
    image::check(exe, sha256)?;
    let data = absolute(data_dir).map_err(|_| INVALID)?;
    if !data.is_dir() || absolute(crate::data::root()?).map_err(|_| INVALID)? != data {
        return Err("无法确认当前数据目录".into());
    }

    let installed = image::current()?;
    let dir = image::install_dir(&installed)?;
    let _root = image::pin(dir)?;
    let original = image::open(&installed)?;
    let old = image::read(&original)?;
    let previous = nsh_updater::sha256(&old);
    if previous.eq_ignore_ascii_case(sha256) {
        return Err("下载内容与当前程序相同".into());
    }

    let stage = tempfile::Builder::new()
        .prefix(image::PREFIX)
        .rand_bytes(image::RANDOM)
        .tempdir_in(dir)
        .map_err(|_| "无法写入安装目录，请检查权限")?;
    let _stage = image::pin(stage.path())?;
    let helper = stage.path().join(HELPER);
    image::write_new(&helper, &old)?;
    let _trusted = image::verify(&helper, &previous)?;
    image::write_new(&stage.path().join(DOWNLOAD), exe)?;
    let mut child =
        start(&helper, dir, INSTALL, &data).map_err(|e| format!("无法启动更新助手（{e}）"))?;
    let result = (|| {
        send(&mut child, sha256.as_bytes())?;
        wait_for(&mut child, VALIDATED)?;
        send(&mut child, COMMIT)
    })();
    if let Err(error) = result {
        stop(&mut child);
        return Err(error);
    }
    // Ownership passes to the running helper. Keep the old EXE and any
    // diagnostic record after success or rollback.
    let _ = stage.keep();
    Ok(())
}

pub(crate) fn helper_main() -> Option<ExitCode> {
    let mut args = env::args_os().skip(1);
    if args.next().as_deref()? != INSTALL {
        return None;
    }
    let outcome = std::panic::catch_unwind(move || {
        let data = args.next().ok_or(INVALID)?;
        if args.next().is_some() {
            return Err(INVALID.into());
        }
        helper(Path::new(&data))
    });
    Some(if matches!(outcome, Ok(Ok(()))) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn helper(data: &Path) -> Result<()> {
    let parent = Parent::identify()?;
    let installed = &parent.image;
    let me = image::current()?;
    let dir = image::staging(&me, installed)?;
    if !data.is_absolute() || !data.is_dir() {
        return Err(INVALID.into());
    }
    let _root = image::pin(image::install_dir(installed)?)?;
    let _stage = image::pin(dir)?;
    let original = image::open(installed)?;
    let old = image::read(&original)?;
    let previous = nsh_updater::sha256(&old);
    let _trusted = image::verify(&me, &previous)?;

    let mut hash = [0; 64];
    io::stdin().read_exact(&mut hash).map_err(|_| INVALID)?;
    let expected = std::str::from_utf8(&hash).map_err(|_| INVALID)?;
    let staged = image::verify(&dir.join(DOWNLOAD), expected)?;
    image::write_new(&dir.join(BACKUP), &old)?;
    let _backup = image::verify(&dir.join(BACKUP), &previous)?;
    signal(VALIDATED)?;
    let mut reply = [0; COMMIT.len()];
    io::stdin().read_exact(&mut reply).map_err(|_| INVALID)?;
    if reply != COMMIT {
        return Err(INVALID.into());
    }

    let result = parent.wait().and_then(|exit| {
        if exit != 0 {
            return Err("原进程未正常退出，未替换程序".into());
        }
        drop(original);
        drop(staged);
        install(installed, dir, &previous, expected, |hash, is_new| {
            launch(installed, data, hash, is_new)
        })
    });
    if let Err(ref error) = result {
        let _ = image::write_new(&dir.join("failure.txt"), error.as_bytes());
    }
    // Only retire verified transaction files. Never recursively purge a
    // user-selected directory, another transaction, or an unknown file.
    remove_verified(&dir.join(DOWNLOAD), expected);
    remove_verified(&dir.join("restore.tmp"), &previous);
    result
}

fn install(
    installed: &Path,
    dir: &Path,
    previous: &str,
    expected: &str,
    mut restart: impl FnMut(&str, bool) -> Result<()>,
) -> Result<()> {
    let incoming = dir.join(DOWNLOAD);
    // The approved old image must still be installed, even if somebody
    // else has just installed the very same release we intended to apply.
    let original = image::verify(installed, previous)?;
    let mut replaced = false;
    let update = (|| {
        // Repeat checks after the original process has exited. The short
        // ReplaceFileW operation needs exclusive access to both file names.
        image::verify(&incoming, expected)?;
        drop(original);
        image::replace(installed, &incoming)?;
        replaced = true;
        restart(expected, true)
    })();
    let Err(error) = update else { return Ok(()) };

    let rollback = (|| -> Result<()> {
        if image::verify(installed, previous).is_err() {
            let backup = image::open(&dir.join(BACKUP))?;
            let bytes = image::read(&backup)?;
            image::check(&bytes, previous)?;
            if installed.try_exists().map_err(|_| INVALID)? {
                // Never overwrite an unrelated file that appeared meanwhile.
                if !replaced {
                    return Err("安装目录中的程序已被其他进程更改".into());
                }
                image::verify(installed, expected)?;
                let restore = dir.join("restore.tmp");
                image::write_new(&restore, &bytes)?;
                image::verify(&restore, previous)?;
                image::replace(installed, &restore)?;
            } else {
                image::write_new(installed, &bytes)?;
            }
        }
        restart(previous, false)
    })();
    match rollback {
        Ok(()) => Err(format!("{error}。已恢复并启动原版本。")),
        Err(reason) => Err(format!(
            "{error}。恢复或启动原版本失败（{reason}），请检查同目录的 {BACKUP}。"
        )),
    }
}

fn start(exe: &Path, dir: &Path, mode: &str, data: &Path) -> io::Result<Child> {
    // No SW_HIDE or hidden console launch: both versions are GUI applications
    // and must remain activatable even if their panels start out hidden.
    let mut command = Command::new(exe);
    command
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(test)]
    if tests::in_fixture() {
        return tests::spawn(&mut command, mode, data);
    }
    command.arg(mode);
    if mode == RESUME {
        command.arg("--data-dir");
    }
    command.arg(data).spawn()
}

fn launch(exe: &Path, data: &Path, hash: &str, is_new: bool) -> Result<()> {
    let _verified = image::verify(exe, hash)?;
    let mut child = start(exe, image::install_dir(exe)?, RESUME, data)
        .map_err(|e| format!("无法启动程序（{e}）"))?;
    let result = wait_for(&mut child, STARTED);
    if is_new && result.is_err() {
        // Only the unconfirmed child created by this call. Never terminate
        // the original MT, a process found by name, or the rollback build.
        stop(&mut child);
    }
    result
}

fn stop(child: &mut Child) {
    if child.kill().is_ok() {
        let _ = child.wait();
    }
}

fn send(child: &mut Child, bytes: &[u8]) -> Result<()> {
    child
        .stdin
        .as_mut()
        .ok_or(INVALID)?
        .write_all(bytes)
        .map_err(|_| "更新助手连接中断".into())
}

fn signal(bytes: &[u8]) -> Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(bytes)
        .and_then(|_| out.flush())
        .map_err(|_| INVALID.into())
}

fn wait_for(child: &mut Child, marker: &[u8]) -> Result<()> {
    let started = Instant::now();
    let mut received = false;
    while started.elapsed() < TIMEOUT {
        if child.try_wait().map_err(|_| INVALID)?.is_some() {
            return Err("更新进程提前退出".into());
        }
        if !received {
            let pipe = child.stdout.as_mut().ok_or(INVALID)?;
            let mut pending = 0;
            // SAFETY: the server endpoint belongs to this child. Never block
            // on read before the small fixed message is fully available.
            if unsafe {
                PeekNamedPipe(
                    pipe.as_raw_handle(),
                    null_mut(),
                    0,
                    null_mut(),
                    &mut pending,
                    null_mut(),
                )
            } == 0
            {
                return Err("更新进程连接中断".into());
            }
            if pending as usize >= marker.len() {
                let mut reply = vec![0; marker.len()];
                pipe.read_exact(&mut reply).map_err(|_| INVALID)?;
                if reply != marker {
                    return Err(INVALID.into());
                }
                received = true;
            }
        }
        if received && (marker == VALIDATED || peer::responsive(child.id())) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(80));
    }
    Err("等待更新进程就绪超时".into())
}

/// Called by the app once the native panels have been mounted. Ordinary
/// launches do not probe the parent process, open files, or signal anything.
pub(crate) fn ready() {
    if env::args_os().nth(1).is_none_or(|arg| arg != RESUME) {
        return;
    }
    drop(announce_once());
}

fn announce_once() -> Option<thread::JoinHandle<()>> {
    // Reopening settings can remount a window and rerun the UI effect.
    static SENT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    SENT.set(()).ok()?;
    thread::Builder::new()
        .name("mt-update-ready".into())
        .spawn(announce)
        .ok()
}

fn announce() {
    let Ok(parent) = Parent::identify() else {
        return;
    };
    let Ok(me) = image::current() else { return };
    let Ok(dir) = image::staging(&parent.image, &me) else {
        return;
    };
    let Ok(backup) = image::open(&dir.join(BACKUP)).and_then(|f| image::read(&f)) else {
        return;
    };
    let hash = nsh_updater::sha256(&backup);
    if image::verify(&parent.image, &hash).is_err() || signal(STARTED).is_err() {
        return;
    }
    // The helper also exits with a diagnostic code after a successful
    // rollback. In either case the verified helper is safe to retire.
    if parent.wait().is_ok() {
        remove_verified(&parent.image, &hash);
    }
}

fn remove_verified(path: &Path, hash: &str) {
    if image::verify(path, hash).is_ok() {
        let _ = fs::remove_file(path);
    }
}
