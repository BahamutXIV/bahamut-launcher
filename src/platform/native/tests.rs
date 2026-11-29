use std::collections::BTreeMap;

use serde_json::Value;

use super::*;
use crate::config::preferences::DisplayMode;

const SESSION: &str = "0123456789abcdef0123456789abcdef0123456789abcdef01234567";
const ROOT: &str = if cfg!(windows) {
    "C:/bhc-fixture"
} else {
    "/bhc-fixture"
};

fn at(rest: &str) -> PathBuf {
    PathBuf::from(format!("{ROOT}/{rest}"))
}

fn fixture(text: &str) -> Value {
    assert!(text.contains("@ROOT@"));
    serde_json::from_str(&text.replace("@ROOT@", ROOT)).unwrap()
}

struct Inputs {
    profile: ServerProfile,
    client: PathBuf,
    install: PathBuf,
    user: PathBuf,
    state: PathBuf,
    shipped: PathBuf,
    display_mode: DisplayMode,
    monitor: Option<String>,
    extensions: NativeExtensions,
}

impl Inputs {
    fn plan(&self, session: &str) -> Result<NativeLaunchPlan, NativePlanError> {
        plan_native_launch(
            &NativeTicketInput {
                client_path: &self.client,
                profile: &self.profile,
                install_root: &self.install,
                user_root: &self.user,
                state_root: &self.state,
                shipped_root: &self.shipped,
                display_mode: self.display_mode,
                borderless_monitor: self.monitor.as_deref(),
                extensions: &self.extensions,
            },
            session,
        )
    }

    fn refused(&self) -> NativePlanError {
        self.plan(SESSION).err().expect("the plan was accepted")
    }

    fn refused_field(&self) -> &'static str {
        match self.refused() {
            NativePlanError::Invalid { field, .. } => field,
            NativePlanError::TooLong => "length",
        }
    }
}

fn extension_values(overrides: &[(&'static str, String)]) -> BTreeMap<&'static str, String> {
    let mut values: BTreeMap<&'static str, String> = BTreeMap::from([
        ("BAHAMUT_RUNTIME_ADDON_MANIFESTS", String::new()),
        ("BAHAMUT_RUNTIME_ADDON_CATALOG", String::new()),
        (
            "BAHAMUT_RUNTIME_ADDON_SETTINGS",
            format!("{ROOT}/state/config/addons"),
        ),
        (
            "BAHAMUT_RUNTIME_CHAT_LOGS",
            format!("{ROOT}/state/logs/chat"),
        ),
        (
            "BAHAMUT_RUNTIME_STARTUP_SCRIPT",
            format!("{ROOT}/state/scripts/default.txt"),
        ),
        (
            "BAHAMUT_RUNTIME_SCREENSHOTS",
            format!("{ROOT}/state/screenshots"),
        ),
        ("BAHAMUT_RUNTIME_SCREENSHOT_FORMAT", "png".into()),
        ("BAHAMUT_RUNTIME_SCREENSHOT_HIDE_OVERLAYS", "true".into()),
        ("BAHAMUT_RUNTIME_SCREENSHOT_HOTKEY", "print_screen".into()),
        ("BAHAMUT_RUNTIME_SCREENSHOT_ENABLED", "true".into()),
        (
            "BAHAMUT_RUNTIME_DISCORD_APPLICATION_ID",
            "100000000000000001".into(),
        ),
        ("BAHAMUT_RUNTIME_DISCORD_ENABLED", "true".into()),
        ("BAHAMUT_RUNTIME_OBJECT_DISTANCE_ENABLED", "false".into()),
        ("BAHAMUT_RUNTIME_OBJECT_DISTANCE_PERCENT", "200".into()),
        ("BAHAMUT_RUNTIME_CAMERA_ZOOM_ENABLED", "false".into()),
        ("BAHAMUT_RUNTIME_CAMERA_ZOOM_LIMIT", "15".into()),
    ]);
    for (name, value) in overrides {
        assert!(values.insert(name, value.clone()).is_some(), "{name}");
    }
    values
}

fn windowed() -> Inputs {
    Inputs {
        profile: ServerProfile {
            display_name: "Bahamut Local".into(),
            host: "127.0.0.1".into(),
            auth_port: 8080,
            lobby_port: 54994,
            use_https: false,
        },
        client: at("shipped/bahamut-client"),
        install: at("game"),
        user: at("user"),
        state: at("state"),
        shipped: at("shipped"),
        display_mode: DisplayMode::Windowed,
        // A saved monitor is not sent outside borderless mode.
        monitor: Some("saved-monitor".into()),
        extensions: NativeExtensions {
            values: extension_values(&[]),
            dat_roots: Vec::new(),
        },
    }
}

fn borderless_overlays() -> Inputs {
    let manifest = |id: &str| format!("{ROOT}/shipped/addons/{id}/addon.toml");
    Inputs {
        profile: ServerProfile {
            display_name: "Example Server".into(),
            host: "game.example.test".into(),
            auth_port: 443,
            lobby_port: 55994,
            use_https: true,
        },
        display_mode: DisplayMode::Borderless,
        monitor: Some(r"\\?\DISPLAY#EXAMPLE".into()),
        extensions: NativeExtensions {
            values: extension_values(&[
                (
                    "BAHAMUT_RUNTIME_ADDON_MANIFESTS",
                    format!("{}\n{}", manifest("wiki"), manifest("fps")),
                ),
                (
                    "BAHAMUT_RUNTIME_ADDON_CATALOG",
                    format!("{}\n{}", manifest("fps"), manifest("wiki")),
                ),
                ("BAHAMUT_RUNTIME_SCREENSHOT_FORMAT", "bmp".into()),
                ("BAHAMUT_RUNTIME_SCREENSHOT_HIDE_OVERLAYS", "false".into()),
                ("BAHAMUT_RUNTIME_SCREENSHOT_HOTKEY", "f9".into()),
                ("BAHAMUT_RUNTIME_SCREENSHOT_ENABLED", "false".into()),
                ("BAHAMUT_RUNTIME_DISCORD_ENABLED", "false".into()),
                ("BAHAMUT_RUNTIME_OBJECT_DISTANCE_ENABLED", "true".into()),
                ("BAHAMUT_RUNTIME_OBJECT_DISTANCE_PERCENT", "300".into()),
                ("BAHAMUT_RUNTIME_CAMERA_ZOOM_ENABLED", "true".into()),
                ("BAHAMUT_RUNTIME_CAMERA_ZOOM_LIMIT", "20".into()),
            ]),
            dat_roots: vec![
                at("state/plugins/dats/first"),
                at("shipped/plugins/dats/second"),
            ],
        },
        ..windowed()
    }
}

#[test]
fn the_planned_ticket_equals_each_shared_fixture() {
    for (inputs, text) in [
        (
            windowed(),
            include_str!("../../../tests/fixtures/launch-ticket/windowed.json"),
        ),
        (
            borderless_overlays(),
            include_str!("../../../tests/fixtures/launch-ticket/borderless-overlays.json"),
        ),
    ] {
        let plan = inputs.plan(SESSION).unwrap();
        let ticket: Value = serde_json::from_slice(&plan.ticket).unwrap();
        assert_eq!(ticket, fixture(text));
        assert_eq!(ticket["extensions"].as_object().unwrap().len(), 16);
        assert!(ticket.get("dev").is_none());
        assert!(ticket["server"].get("profile").is_none());
    }
}

#[test]
fn the_session_travels_only_in_the_one_line_ticket() {
    let inputs = borderless_overlays();
    let plan = inputs.plan(SESSION).unwrap();
    assert_eq!(plan.program, inputs.client);
    assert_eq!(plan.args, [OsString::from("play")]);
    assert_eq!(plan.current_dir, inputs.install);

    let text = std::str::from_utf8(&plan.ticket).unwrap();
    assert!(text.ends_with('\n'));
    assert_eq!(text.matches('\n').count(), 1);
    assert_eq!(text.matches(SESSION).count(), 1);

    for outside in [
        format!("{:?}", plan.program),
        format!("{:?}", plan.args),
        format!("{:?}", plan.current_dir),
        format!("{:?}", inputs.profile),
        format!("{:?}", inputs.extensions),
    ] {
        assert!(!outside.contains(SESSION), "{outside}");
    }
}

#[test]
fn an_empty_monitor_is_sent_when_borderless_has_none_saved() {
    let mut inputs = borderless_overlays();
    inputs.monitor = None;
    let ticket: Value = serde_json::from_slice(&inputs.plan(SESSION).unwrap().ticket).unwrap();
    assert_eq!(ticket["display"]["borderless_monitor"], "");
    inputs.display_mode = DisplayMode::FullScreen;
    inputs.monitor = Some("m".repeat(MONITOR_MAX_BYTES + 1));
    let ticket: Value = serde_json::from_slice(&inputs.plan(SESSION).unwrap().ticket).unwrap();
    assert_eq!(ticket["display"]["mode"], "fullscreen");
    assert_eq!(ticket["display"]["borderless_monitor"], "");
}

#[test]
fn values_past_the_client_limits_are_refused_and_not_shortened() {
    type Edit = fn(&mut Inputs, usize);
    let cases: [(&str, usize, Edit); 3] = [
        ("server.name", NAME_MAX_BYTES, |inputs, length| {
            inputs.profile.display_name = "n".repeat(length);
        }),
        ("server.lobby_host", HOST_MAX_BYTES, |inputs, length| {
            inputs.profile.host = "h".repeat(length);
        }),
        (
            "display.borderless_monitor",
            MONITOR_MAX_BYTES,
            |inputs, length| inputs.monitor = Some("m".repeat(length)),
        ),
    ];
    for (field, max, edit) in cases {
        let mut inputs = borderless_overlays();
        edit(&mut inputs, max);
        assert!(inputs.plan(SESSION).is_ok(), "{field}");
        edit(&mut inputs, max + 1);
        assert_eq!(inputs.refused_field(), field);
    }

    // The URL is built from the host, so a long host reaches the URL limit.
    let mut inputs = windowed();
    inputs.profile.host = "h".repeat(BASE_URL_MAX_BYTES);
    assert!(inputs.plan(SESSION).is_err());

    let mut inputs = windowed();
    inputs.extensions.values.insert(
        "BAHAMUT_RUNTIME_ADDON_CATALOG",
        "c".repeat(NATIVE_TICKET_MAX_BYTES),
    );
    assert_eq!(inputs.refused(), NativePlanError::TooLong);
}

#[test]
fn the_ticket_limit_counts_the_line_terminator() {
    let mut inputs = windowed();
    let base = inputs.plan(SESSION).unwrap().ticket.len();
    let room = NATIVE_TICKET_MAX_BYTES - base;
    let set = |inputs: &mut Inputs, length| {
        inputs
            .extensions
            .values
            .insert("BAHAMUT_RUNTIME_ADDON_CATALOG", "c".repeat(length));
    };
    set(&mut inputs, room);
    assert_eq!(
        inputs.plan(SESSION).unwrap().ticket.len(),
        NATIVE_TICKET_MAX_BYTES
    );
    set(&mut inputs, room + 1);
    assert_eq!(inputs.refused(), NativePlanError::TooLong);
}

#[test]
fn hosts_follow_the_client_rule() {
    for host in ["localhost", "a_b.example-1.test", "::1", "[::1]"] {
        let mut inputs = windowed();
        inputs.profile.host = host.into();
        assert!(inputs.plan(SESSION).is_ok(), "{host}");
    }
    for host in [
        "",
        " host",
        "host:1",
        "bad/host",
        "user@host",
        "h\u{e9}.test",
        "[host]",
    ] {
        let mut inputs = windowed();
        inputs.profile.host = host.into();
        assert_eq!(inputs.refused_field(), "server.lobby_host", "{host:?}");
    }
}

#[test]
fn bad_fields_are_refused_by_name_without_their_value() {
    type Edit = fn(&mut Inputs);
    let cases: [(&str, Edit); 9] = [
        ("native_client_path", |i| i.client = "client".into()),
        ("install_root", |i| i.install = "secret-relative".into()),
        ("user_root", |i| i.user = at("secret\nuser")),
        ("state_root", |i| i.state = "".into()),
        ("shipped_root", |i| i.shipped = "secret-relative".into()),
        ("overlay_roots", |i| {
            i.extensions.dat_roots.push("secret-relative".into())
        }),
        ("server.lobby_port", |i| i.profile.lobby_port = 0),
        ("server.name", |i| {
            i.profile.display_name = "secret\u{7}".into()
        }),
        ("extensions", |i| {
            i.extensions
                .values
                .insert("BAHAMUT_RUNTIME_CHAT_LOGS", "secret\0".into());
        }),
    ];
    for (field, edit) in cases {
        let mut inputs = windowed();
        edit(&mut inputs);
        assert_eq!(inputs.refused_field(), field);
        assert!(!inputs.refused().to_string().contains("secret"), "{field}");
    }

    let mut inputs = windowed();
    inputs.extensions.values.remove("BAHAMUT_RUNTIME_CHAT_LOGS");
    assert_eq!(inputs.refused_field(), "extensions");
    inputs
        .extensions
        .values
        .insert("BAHAMUT_RUNTIME_XHBAR_ENABLED", "true".into());
    assert_eq!(inputs.refused_field(), "extensions");
}

#[cfg(unix)]
#[test]
fn a_path_without_utf8_is_refused() {
    use std::os::unix::ffi::OsStrExt;
    let mut inputs = windowed();
    inputs.user = PathBuf::from(std::ffi::OsStr::from_bytes(b"/user\xff"));
    assert_eq!(inputs.refused_field(), "user_root");
}

#[test]
fn the_session_must_be_56_hex_digits() {
    let inputs = windowed();
    assert!(inputs.plan(&SESSION.to_ascii_uppercase()).is_ok());
    let not_hex = format!("{}g", &SESSION[..55]);
    for session in ["", &SESSION[..55], not_hex.as_str()] {
        let error = inputs.plan(session).err().unwrap();
        assert!(matches!(
            error,
            NativePlanError::Invalid {
                field: "session_id",
                ..
            }
        ));
        assert!(!error.to_string().contains(&SESSION[..16]));
    }
}
