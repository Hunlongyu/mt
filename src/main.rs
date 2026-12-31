#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod clips;
#[cfg(windows)]
mod data;
#[cfg(any(windows, test))]
mod gestures;
#[cfg(any(windows, test))]
mod history;
#[cfg(windows)]
mod launcher_layout;
#[cfg(windows)]
mod platform;
#[cfg(windows)]
mod screen_lock;
#[cfg(windows)]
mod ui;
#[cfg(windows)]
mod update;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use nsh_platform_windows::{AppOptions, AppSource, Root, run_app};

    // Older shortcuts used this for an isolated, in-memory demo. Never
    // silently fall through to a real profile, clipboard capture or helpers.
    if std::env::args_os()
        .skip(1)
        .any(|arg| arg.eq_ignore_ascii_case("--preview"))
    {
        return std::process::ExitCode::FAILURE;
    }
    if let Some(result) = platform::windows::update_install::helper_main() {
        return result;
    }
    if let Some(result) = platform::windows::clipboard::helper_main() {
        return result;
    }
    if let Some(result) = platform::windows::gesture_admin::helper_main() {
        return result;
    }
    if let Some(result) = clips::maintenance_main() {
        return result;
    }
    // Only the GUI owns the data root. Helpers above must be able to run
    // alongside it. NSH's built-in forwarding may start a second GUI on timeout.
    let _instance = match platform::windows::instance::start() {
        Ok(Some(primary)) => primary,
        Ok(None) => return std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("无法建立 MT 单实例服务（{error}）");
            return std::process::ExitCode::FAILURE;
        }
    };
    run_app(
        AppSource::Rust(Root::of::<ui::App>()),
        AppOptions {
            // Preserve the existing Windows app identity across updates.
            app_id: "dev.hly.com.mt.preview".into(),
            title: "MT".into(),
            ..Default::default()
        },
    )
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("MT 目前仅支持 Windows。");
    std::process::ExitCode::FAILURE
}
