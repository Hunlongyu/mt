use super::*;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};

#[test]
fn only_fixed_numeric_arguments_enter_the_helper() {
    let id = "00112233445566778899aabbccddeeff";
    let args = [SWITCH, "42", id].map(OsString::from);
    let parsed = Session::parse(&args).unwrap();
    assert_eq!(parsed.parent, 42);
    assert_eq!(format!("{:032x}", parsed.id), id);
    assert_ne!(parsed.hello(411), parsed.hello(412));
    for invalid in [
        [SWITCH, "0", id],
        [SWITCH, "-1", id],
        [SWITCH, "3", "not-a-pipe-name"],
        [SWITCH, "3", "00112233445566778899aabbccddeef/"],
        ["--preview", "3", id],
    ] {
        assert!(Session::parse(&invalid.map(OsString::from)).is_err());
    }
    assert!(Session::parse(&args[..2]).is_err());
    let mut extra = args.to_vec();
    extra.push("extra".into());
    assert!(Session::parse(&extra).is_err());
}

#[test]
fn whitelist_is_closed_to_other_input_and_programs() {
    for (action, _) in Action::ALL {
        let command = Command::Gesture(action);
        assert_eq!(command.code().is_ok(), permitted(action));
        if let Ok(code) = command.code() {
            assert_eq!(Command::parse(code), Ok(command));
        }
    }
    for action in [
        Action::Open,
        Action::Shortcut,
        Action::OpenDirectory,
        Action::Paste,
        Action::Copy,
        Action::Delete,
        Action::Mute,
        Action::PlayPause,
        Action::VolumeUp,
        Action::VolumeDown,
        Action::NoOp,
    ] {
        assert!(!permitted(action));
    }
    assert_eq!(Command::parse(MENU), Ok(Command::ContextMenu));
    assert_eq!(Command::parse(6), Ok(Command::Gesture(Action::Refresh)));
    for code in [0, 14, MENU + 1, u32::MAX] {
        assert!(Command::parse(code).is_err());
    }
}

#[test]
fn invalid_replayed_or_stale_messages_are_rejected() {
    let request = Request {
        hwnd: 75,
        pid: 102,
        command: Command::ContextMenu,
    };
    let frame = request.encode(1, 1000).unwrap();
    assert_eq!(Request::decode(frame, 1, 1250), Ok(request));
    for (sequence, now) in [(0, 1000), (2, 1000), (1, 1251), (1, 999)] {
        assert!(Request::decode(frame, sequence, now).is_err());
    }
    for field in [0..4, 8..12, 12..16, 16..24] {
        let mut bad = frame;
        bad[field].fill(0);
        assert!(Request::decode(bad, 1, 1001).is_err());
    }
}

/// Both endpoints belong to the test process. No launch, elevation, action
/// dispatch or window access is performed by the pipe tests.
fn endpoints() -> (Pipe, Pipe) {
    let session = Session::new().unwrap();
    let server = pipe::listen(&session.name(), "OW").unwrap();
    assert!(pipe::listen(&session.name(), "OW").is_err());
    let client = Pipe::join(&session.name(), session.parent).unwrap();
    // SAFETY: read-only handle to this test process.
    let peer = owned(unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            session.parent,
        )
    })
    .unwrap();
    let server = Pipe::accept(server, peer, session.parent).unwrap();
    (server, client)
}

#[test]
fn channel_checks_message_boundaries_and_revokes_on_drop() {
    let (server, client) = endpoints();
    assert!(client.alive() && server.alive());
    server.send(b"MT-GST01", 1000).unwrap();
    assert_eq!(&client.receive::<8>(1000).unwrap(), b"MT-GST01");
    client.send(b"MT-READY", 1000).unwrap();
    assert_eq!(&server.receive::<8>(1000).unwrap(), b"MT-READY");
    client.send(b"short", 1000).unwrap();
    assert!(server.receive::<8>(1000).is_err());
    server.send(b"oversized", 1000).unwrap();
    assert!(client.receive::<8>(1000).is_err());
    drop(server);
    assert!(!client.alive());
}

#[test]
fn timed_out_overlapped_read_is_drained() {
    let (server, client) = endpoints();
    assert!(client.receive::<8>(10).is_err());
    server.send(b"MT-GST01", 1000).unwrap();
    assert_eq!(&client.receive::<8>(1000).unwrap(), b"MT-GST01");
    drop(server);
    assert!(client.receive::<8>(1000).is_err());
}
