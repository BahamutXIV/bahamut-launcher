//! Opt-in live check of the native launch library against a local server and a real native
//! client. It drives no launcher window, so it does not check GUI Play. Every path and
//! credential comes from the environment. See `docs/development.md`, "Native client live
//! check".

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bahamut_launcher::auth::client::{AuthClient, SessionValidation};
use bahamut_launcher::auth::types::LoginRequest;
use bahamut_launcher::config::dirs;
use bahamut_launcher::config::extension_config::{DatsConfig, ExtensionsConfig};
use bahamut_launcher::config::launcher_ini::LauncherConfig;
use bahamut_launcher::config::preferences::{ClientKind, ScreenshotSettings};
use bahamut_launcher::config::retail_game;
use bahamut_launcher::content::manifest::shipped_manifest;
use bahamut_launcher::extensions::ExtensionLayout;
use bahamut_launcher::install_check::{self, InstallState};
use bahamut_launcher::platform::LaunchError;
use bahamut_launcher::platform::native::{
    NATIVE_READINESS_DEADLINE, NativeLaunchRequest, launch_native, native_log_path,
};
use bahamut_launcher::profiles::ServerProfile;
use zeroize::Zeroizing;

/// A temporary directory that receives everything this check writes.
const ROOT: &str = "BHC_NATIVE_LIVE_ROOT";
/// The game install, which is only read.
const INSTALL: &str = "BHC_NATIVE_LIVE_INSTALL";
/// The executable to start as `native_client_path`.
const CLIENT: &str = "BHC_NATIVE_LIVE_CLIENT";
const AUTH_PORT: &str = "BHC_NATIVE_LIVE_AUTH_PORT";
const AUTH_HOST: &str = "BHC_NATIVE_LIVE_AUTH_HOST";
const LOBBY_PORT: &str = "BHC_NATIVE_LIVE_LOBBY_PORT";
const USERNAME: &str = "BHC_NATIVE_LIVE_USERNAME";
const PASSWORD: &str = "BHC_NATIVE_LIVE_PASSWORD";
/// `select` for a client scripted to reach character select and close there without a pick,
/// `zone` for one scripted to enter the world and leave through its time limit.
const STAGE: &str = "BHC_NATIVE_LIVE_STAGE";
/// How long the client may run after it reports ready.
const RUN_LIMIT: Duration = Duration::from_secs(180);

fn required(name: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| panic!("the live check needs {name}"))
}

fn required_path(name: &str) -> PathBuf {
    let path = PathBuf::from(required(name));
    assert!(path.is_absolute(), "{name} must be an absolute path");
    path
}

fn assert_inside(root: &Path, name: &str) {
    let path = fs::canonicalize(required_path(name))
        .unwrap_or_else(|error| panic!("{name} is not a directory: {error}"));
    assert!(path.starts_with(root), "{name} must lie inside {ROOT}");
}

fn contains_ignoring_case(bytes: &[u8], needle: &str) -> bool {
    let needle = needle.to_ascii_lowercase().into_bytes();
    let first = needle[0];
    let lower = Zeroizing::new(bytes.to_ascii_lowercase());
    lower
        .iter()
        .enumerate()
        .any(|(at, byte)| *byte == first && lower[at..].starts_with(&needle))
}

/// Every file under `root`, links not followed.
fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).unwrap() {
            let entry = entry.unwrap();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                files.push(entry.path());
            }
        }
    }
    files
}

/// The process table with arguments, and with the environment where `ps` shows it.
fn process_table() -> Vec<Vec<u8>> {
    let mut tables = Vec::new();
    let mut variants: Vec<&[&str]> = vec![&["-Aww", "-o", "pid=,command="]];
    if cfg!(target_os = "macos") {
        variants.push(&["-Aww", "-E", "-o", "pid=,command="]);
    }
    for arguments in variants {
        let output = std::process::Command::new("ps")
            .args(arguments)
            .output()
            .expect("ps runs");
        assert!(output.status.success(), "ps failed");
        tables.push(output.stdout);
    }
    tables
}

/// A new client bound to the issuing endpoint, as the shell builds for each Play. A pooled
/// connection that sat idle off the runtime would make the verdict `Unknown`.
fn session_client(profile: &ServerProfile, endpoint: &str) -> AuthClient {
    AuthClient::for_session(&profile.api_base(), Some(endpoint)).unwrap()
}

/// Revokes the session however the check ends.
struct Revoke<'a> {
    runtime: &'a tokio::runtime::Runtime,
    profile: &'a ServerProfile,
    endpoint: &'a str,
    session: Zeroizing<String>,
    config_sys: PathBuf,
}

impl Drop for Revoke<'_> {
    fn drop(&mut self) {
        let client = session_client(self.profile, self.endpoint);
        match self.runtime.block_on(client.logout(&self.session)) {
            Ok(()) => println!("live: session revoked"),
            // The error is not printed: its URL holds the session id. A server may leave the
            // route unimplemented, and the session then lapses on its own.
            Err(_) => println!("live: the server did not revoke the session"),
        }
        let _ = fs::remove_file(&self.config_sys);
    }
}

#[test]
#[ignore = "needs a local server, a native client, a game install and a throwaway HOME"]
fn the_launch_library_takes_a_real_native_client_to_a_clean_exit() {
    let root = fs::canonicalize(required_path(ROOT)).expect("the live root exists");
    // Nothing may reach the user's own launcher state or retail user directory.
    assert_inside(&root, "HOME");
    assert_inside(&root, "BAHAMUT_LAUNCHER_HOME");
    let install = required_path(INSTALL);
    let client_path = required_path(CLIENT);
    let stage = required(STAGE);
    assert!(
        matches!(stage.as_str(), "select" | "zone"),
        "{STAGE} is select or zone"
    );
    let host = required(AUTH_HOST);
    assert!(
        matches!(host.as_str(), "127.0.0.1" | "localhost"),
        "the live check runs only against a loopback server"
    );
    let profile = ServerProfile {
        display_name: "Live Check".into(),
        host,
        auth_port: required(AUTH_PORT).parse().expect("a port"),
        lobby_port: required(LOBBY_PORT).parse().expect("a port"),
        use_https: false,
    };

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let auth = AuthClient::new(&profile.api_base()).unwrap();
    let login = runtime
        .block_on(auth.login(&LoginRequest {
            username: required(USERNAME),
            password: Zeroizing::new(required(PASSWORD)),
        }))
        .expect("the local account logs in");
    let session = Zeroizing::new(login.session_id);

    let layout = ExtensionLayout::new(&root.join("shipped"), &root.join("state"));
    layout.create().unwrap();
    fs::create_dir_all(&layout.install_root).unwrap();
    let user_root = root.join("user");
    fs::create_dir_all(&user_root).unwrap();
    let config_sys = user_root.join(dirs::RETAIL_CONFIG_SYS_FILE);
    let _revoke = Revoke {
        runtime: &runtime,
        profile: &profile,
        endpoint: auth.endpoint(),
        session: session.clone(),
        config_sys: config_sys.clone(),
    };

    // Defaults in memory: loading would import a retail config.sys.
    let mut config = LauncherConfig::defaults();
    config.preferences.launcher.client_kind = ClientKind::Native;
    config.preferences.launcher.native_client_path = Some(client_path.clone());
    retail_game::prepare_at_paths_with_native_resolution(
        &mut config,
        &root.join("state/config/bahamut.ini"),
        &config_sys,
        None,
    )
    .expect("config.sys is prepared in the live root");
    assert_eq!(
        install_check::check_install(Some(&install), ClientKind::Native).state,
        InstallState::Ready
    );

    let inventory = shipped_manifest().unwrap().base.unwrap().final_files;
    let extensions = ExtensionsConfig::default();
    let dats = DatsConfig::default();
    let screenshot = ScreenshotSettings::default();
    let request = NativeLaunchRequest {
        profile: &profile,
        game_dir: &install,
        user_root: &user_root,
        layout: &layout,
        display_mode: config.preferences.game.display_mode,
        borderless_monitor: None,
        client_path_override: config.preferences.launcher.native_client_path.as_deref(),
        inventory: &inventory,
        extensions: &extensions,
        dats: &dats,
        screenshot: &screenshot,
        discord_application_id: "0",
        readiness_deadline: NATIVE_READINESS_DEADLINE,
    };
    let log_path = native_log_path(&layout.state_root);

    // A token the server never issued stops before any client starts.
    let fabricated = "0f".repeat(28);
    let check = |token: &str, expected: SessionValidation| {
        let client = session_client(&profile, auth.endpoint());
        let verdict = runtime.block_on(client.validate_session(token));
        // An inconclusive answer would let Play continue, which proves no revalidation.
        assert_eq!(verdict, expected, "the server's session verdict");
        println!("live: the server answered {verdict:?}");
        verdict
    };
    let refused = launch_native(&request, &fabricated, || {
        check(&fabricated, SessionValidation::Invalid)
    });
    assert!(matches!(refused, Err(LaunchError::SessionRejected)));
    assert!(!log_path.exists(), "a rejected session started a client");
    println!("live: a fabricated token was rejected by the server and nothing started");

    let started = Instant::now();
    let game = launch_native(&request, &session, || {
        check(&session, SessionValidation::Valid)
    })
    .unwrap_or_else(|error| panic!("the native launch failed: {error}"));
    println!(
        "live: the launcher received SUCCESS from pid {} after {} ms",
        game.pid,
        started.elapsed().as_millis()
    );
    let ready = format!("SUCCESS pid={} ready_signal", game.pid);
    assert!(
        fs::read_to_string(&log_path)
            .unwrap()
            .lines()
            .any(|line| line == ready),
        "the log holds no readiness line for the launched pid"
    );

    let running = Instant::now();
    let mut scans = 0;
    let mut client_seen = false;
    while !game.has_exited() {
        assert!(
            running.elapsed() < RUN_LIMIT,
            "the client is still running; stop pid {}",
            game.pid
        );
        for table in process_table() {
            assert!(
                !contains_ignoring_case(&table, &session),
                "the session id is visible in the process table"
            );
            let prefix = format!("{} ", game.pid);
            client_seen |= String::from_utf8_lossy(&table)
                .lines()
                .any(|line| line.trim_start().starts_with(&prefix) && line.contains(" play"));
        }
        scans += 1;
        std::thread::sleep(Duration::from_secs(2));
    }
    assert!(client_seen, "no process scan saw the running client");
    println!("live: {scans} process table scans, no session id, client observed");

    let log = fs::read_to_string(&log_path).unwrap();
    let exit_code = game
        .exit_code()
        .expect("the launcher recorded no exit code");
    if stage == "select" {
        let roster = log.lines().find_map(|line| {
            line.strip_prefix("boot: roster ")?
                .strip_suffix(" characters")?
                .parse::<u32>()
                .ok()
        });
        assert!(
            roster.is_some_and(|count| count >= 1),
            "the lobby sent no roster; client log:\n{log}"
        );
        assert!(
            !log.lines().any(|line| line.starts_with("boot: select id=")),
            "a character was picked"
        );
        assert!(
            log.lines().any(|line| line.starts_with("boot: closed on ")),
            "the client did not close from the boot stage; client log:\n{log}"
        );
        println!(
            "live: roster of {} characters, no pick, closed on the boot stage, exit code {exit_code}",
            roster.unwrap()
        );
    } else {
        assert_eq!(exit_code, 0, "client log:\n{log}");
        println!("live: zone run, exit code 0");
    }

    let files = files_under(&root);
    for file in &files {
        assert!(
            !contains_ignoring_case(&fs::read(file).unwrap(), &session),
            "the session id is in {}",
            file.display()
        );
    }
    println!(
        "live: {} files under the live root, no session id",
        files.len()
    );
}
