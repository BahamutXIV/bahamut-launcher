//! Spawn, readiness, exit and ordering tests for the native launch. This binary is also the stub
//! client: the launcher starts it again with the single argument `play`, and a `stub-behaviour`
//! file in the working directory says what that client does.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bahamut_launcher::auth::client::{AuthClient, SessionValidation};
use bahamut_launcher::config::extension_config::{DatsConfig, ExtensionsConfig};
use bahamut_launcher::config::preferences::{DisplayMode, ScreenshotSettings};
use bahamut_launcher::content::manifest::InstallFile;
use bahamut_launcher::extensions::{ExtensionLayout, HelperErrorCode};
use bahamut_launcher::platform::native::{
    NATIVE_PREVIOUS_LOG_FILE_NAME, NativeClientFailure, NativeFailureArea, NativeLaunchRequest,
    launch_native, native_log_path,
};
use bahamut_launcher::platform::{LaunchError, LaunchedGame};
use bahamut_launcher::profiles::ServerProfile;
use httpmock::prelude::*;

const SESSION: &str = "0123456789abcdef0123456789abcdef0123456789abcdef01234567";
const BEHAVIOUR_FILE: &str = "stub-behaviour";
/// Long enough for a loaded host to start a process.
const DEADLINE: Duration = Duration::from_secs(60);

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // `cargo test play` also passes `play`, so the behaviour file decides.
    if args.len() == 2 && args[1] == "play" && Path::new(BEHAVIOUR_FILE).is_file() {
        stub_client(&args);
    }
    run_tests(&args[1..]);
}

// ---- the stub client ----

fn stub_client(args: &[String]) -> ! {
    let behaviour = fs::read_to_string(BEHAVIOUR_FILE).expect("stub behaviour");
    let mut words = behaviour.split_whitespace();
    let mode = words.next().unwrap_or_default();
    let argument = words.next().unwrap_or_default();
    fs::write("stub-pid", std::process::id().to_string()).unwrap();
    if mode == "closes-stdin" {
        say(&format!("SUCCESS pid={} ready_signal", std::process::id()));
        std::process::exit(0);
    }
    let mut ticket = Vec::new();
    std::io::stdin().read_to_end(&mut ticket).unwrap();
    fs::write("stub-ticket", &ticket).unwrap();
    let success = || say(&format!("SUCCESS pid={} ready_signal", std::process::id()));
    let code = || argument.parse::<i32>().unwrap();
    match mode {
        "success" => {
            success();
            let started = Instant::now();
            while !Path::new("release").exists() && started.elapsed() < DEADLINE {
                std::thread::sleep(Duration::from_millis(20));
            }
            std::process::exit(code());
        }
        "error" => {
            say(&format!("ERROR {argument} the stub detail"));
            std::process::exit(2);
        }
        "silent" => {
            eprintln!("stub diagnostics before exit");
            std::process::exit(code());
        }
        "hang" => loop {
            eprintln!("stub heartbeat");
            std::thread::sleep(Duration::from_millis(50));
        },
        "interleave" => {
            for index in 0..50 {
                eprintln!("stderr line {index}");
                say(&format!("stdout line {index}"));
            }
            success();
            eprintln!("stderr after ready");
            std::process::exit(0);
        }
        "report-spawn" => {
            say(&format!("argv={:?}", &args[1..]));
            let needle = SESSION.to_ascii_lowercase();
            let hits = std::env::vars_os()
                .filter(|(name, value)| {
                    [name, value].iter().any(|text| {
                        text.to_string_lossy()
                            .to_ascii_lowercase()
                            .contains(&needle)
                    })
                })
                .count();
            say(&format!("env-session-hits={hits}"));
            let names: Vec<String> = std::env::vars_os()
                .map(|(name, _)| name.to_string_lossy().into_owned())
                .collect();
            fs::write("stub-env-names", names.join("\n")).unwrap();
            say(&format!(
                "cwd={}",
                std::env::current_dir().unwrap().display()
            ));
            #[cfg(unix)]
            // SAFETY: getpgrp takes no arguments and cannot fail.
            fs::write("stub-pgrp", unsafe { libc::getpgrp() }.to_string()).unwrap();
            success();
            std::process::exit(0);
        }
        "echo-session" => {
            let value: serde_json::Value = serde_json::from_slice(&ticket).unwrap();
            let session = value["session_id"].as_str().unwrap();
            eprintln!("leak ab{session}cd {}", session.to_ascii_uppercase());
            if argument == "error" {
                say(&format!("ERROR ClientCheckFailed saw ff{session}ff"));
            }
            std::process::exit(1);
        }
        other => panic!("unknown stub behaviour {other:?}"),
    }
}

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{line}").unwrap();
    out.flush().unwrap();
}

// ---- the fixture ----

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    layout: ExtensionLayout,
}

impl Fixture {
    fn new(behaviour: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        // The Windows verbatim prefix of a canonical path is not what a launcher passes.
        let root = if cfg!(windows) {
            temp.path().to_path_buf()
        } else {
            root
        };
        fs::create_dir_all(root.join("game/data")).unwrap();
        fs::create_dir_all(root.join("game/client")).unwrap();
        fs::write(root.join("game/data/one.DAT"), b"1234").unwrap();
        fs::create_dir_all(root.join("shipped")).unwrap();
        let layout = ExtensionLayout::new(&root.join("shipped"), &root.join("state"));
        layout.create().unwrap();
        let fixture = Self {
            _temp: temp,
            root,
            layout,
        };
        fixture.behave(behaviour);
        fixture
    }

    fn game(&self) -> PathBuf {
        self.root.join("game")
    }

    fn behave(&self, behaviour: &str) {
        fs::write(self.game().join(BEHAVIOUR_FILE), behaviour).unwrap();
    }

    fn log_path(&self) -> PathBuf {
        native_log_path(&self.layout.state_root)
    }

    fn log(&self) -> String {
        fs::read_to_string(self.log_path()).unwrap()
    }

    fn spawned(&self) -> bool {
        self.log_path().exists() || self.game().join("stub-pid").exists()
    }

    fn launch_with(
        &self,
        inventory_length: u64,
        client: Option<&Path>,
        deadline: Duration,
        check: impl FnOnce() -> SessionValidation,
    ) -> Result<LaunchedGame, LaunchError> {
        let profile = ServerProfile {
            display_name: "Stub".into(),
            host: "127.0.0.1".into(),
            auth_port: 8080,
            lobby_port: 54994,
            use_https: false,
        };
        let inventory = [InstallFile {
            path: "data/one.DAT".into(),
            length: inventory_length,
            sha256: "0".repeat(64),
        }];
        launch_native(
            &NativeLaunchRequest {
                profile: &profile,
                game_dir: &self.game(),
                user_root: &self.root.join("user"),
                layout: &self.layout,
                display_mode: DisplayMode::Windowed,
                borderless_monitor: None,
                client_path_override: client,
                inventory: &inventory,
                extensions: &ExtensionsConfig::default(),
                dats: &DatsConfig::default(),
                screenshot: &ScreenshotSettings::default(),
                discord_application_id: "1",
                readiness_deadline: deadline,
            },
            SESSION,
            check,
        )
    }

    fn launch(&self) -> Result<LaunchedGame, LaunchError> {
        let stub = std::env::current_exe().unwrap();
        self.launch_with(4, Some(&stub), DEADLINE, || SessionValidation::Valid)
    }

    fn failure(&self) -> NativeClientFailure {
        match self.launch() {
            Err(LaunchError::NativeClient(failure)) => failure,
            Err(other) => panic!("expected a client failure, got {other:?}"),
            Ok(_) => panic!("expected a client failure, the launch succeeded"),
        }
    }
}

fn wait_for_exit(game: &LaunchedGame) {
    let started = Instant::now();
    while !game.has_exited() {
        assert!(started.elapsed() < DEADLINE, "no exit signal");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn assert_no_session(text: &str) {
    assert!(!text.to_ascii_lowercase().contains(SESSION), "{text}");
}

// ---- the tests ----

fn success_returns_the_client_pid_and_records_each_exit_code() {
    for code in [0, 1, 5] {
        let fixture = Fixture::new(&format!("success {code}"));
        let game = fixture.launch().unwrap();
        let log = fixture.log();
        assert!(
            log.contains(&format!("SUCCESS pid={} ready_signal", game.pid)),
            "{log}"
        );
        assert!(!game.has_exited());
        assert_eq!(game.exit_code(), None);
        fs::write(fixture.game().join("release"), b"").unwrap();
        wait_for_exit(&game);
        assert_eq!(game.exit_code(), Some(code));
    }
}

fn each_error_code_fails_the_launch_in_its_own_area() {
    for (word, code, area) in [
        (
            "InvalidHandoff",
            Some(HelperErrorCode::InvalidHandoff),
            NativeFailureArea::Preparation,
        ),
        (
            "ClientCheckFailed",
            Some(HelperErrorCode::ClientCheckFailed),
            NativeFailureArea::RepairRequired,
        ),
        (
            "InstallGateFailed",
            Some(HelperErrorCode::InstallGateFailed),
            NativeFailureArea::RepairRequired,
        ),
        (
            "StartupScriptRejected",
            Some(HelperErrorCode::StartupScriptRejected),
            NativeFailureArea::Extensions,
        ),
        ("FutureFailure", None, NativeFailureArea::Other),
    ] {
        let fixture = Fixture::new(&format!("error {word}"));
        let failure = fixture.failure();
        assert_eq!(failure.code, code, "{word}");
        assert_eq!(failure.area(), area, "{word}");
        assert!(failure.detail.contains("the stub detail"), "{failure:?}");
        assert!(!failure.to_string().contains("helper"), "{failure}");
    }
}

fn an_exit_without_a_line_maps_by_exit_code_and_keeps_the_tail() {
    for (code, area) in [
        (1, NativeFailureArea::Other),
        (2, NativeFailureArea::Preparation),
        (3, NativeFailureArea::RepairRequired),
        (4, NativeFailureArea::Extensions),
    ] {
        let fixture = Fixture::new(&format!("silent {code}"));
        let failure = fixture.failure();
        assert_eq!(failure.code, None);
        assert_eq!(failure.exit_code, Some(code));
        assert_eq!(failure.area(), area, "{code}");
        assert!(
            failure.detail.contains("before reporting readiness")
                && failure.detail.contains("stub diagnostics before exit"),
            "{failure:?}"
        );
        assert!(!failure.to_string().contains("helper"), "{failure}");
    }
}

fn the_deadline_kills_and_reaps_a_silent_client() {
    let fixture = Fixture::new("hang");
    let stub = std::env::current_exe().unwrap();
    let deadline = Duration::from_secs(3);
    let started = Instant::now();
    let result = fixture.launch_with(4, Some(&stub), deadline, || SessionValidation::Valid);
    assert!(started.elapsed() < DEADLINE);
    let Err(LaunchError::NativeClient(failure)) = result else {
        panic!("expected a client failure");
    };
    assert!(
        failure
            .detail
            .contains("neither SUCCESS nor ERROR within 3000 ms"),
        "{failure:?}"
    );
    assert_eq!(failure.area(), NativeFailureArea::Other);
    let after_kill = fixture.log();
    assert!(after_kill.contains("stub heartbeat"), "{after_kill}");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(fixture.log(), after_kill, "the client is still running");
    #[cfg(unix)]
    {
        let pid: libc::pid_t = fs::read_to_string(fixture.game().join("stub-pid"))
            .unwrap()
            .parse()
            .unwrap();
        // A killed but unreaped child still answers kill(pid, 0).
        // SAFETY: signal 0 only probes for the process.
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }
}

fn each_launch_rotates_the_previous_log() {
    let fixture = Fixture::new("silent 1");
    fixture.failure();
    let first = fixture.log();
    fixture.behave("silent 2");
    fs::write(
        fixture.log_path(),
        format!("{first}marker of the first run\n"),
    )
    .unwrap();
    fixture.failure();
    let previous = fs::read_to_string(
        fixture
            .log_path()
            .with_file_name(NATIVE_PREVIOUS_LOG_FILE_NAME),
    )
    .unwrap();
    assert!(previous.contains("marker of the first run"), "{previous}");
    assert!(!fixture.log().contains("marker of the first run"));
    // A third launch replaces the older backup.
    fixture.failure();
    let previous = fs::read_to_string(
        fixture
            .log_path()
            .with_file_name(NATIVE_PREVIOUS_LOG_FILE_NAME),
    )
    .unwrap();
    assert!(!previous.contains("marker of the first run"));
    assert_eq!(
        fixture.log_path(),
        fixture
            .layout
            .state_root
            .join("logs/client/bahamut-client.log")
    );
}

fn both_streams_share_one_log_without_overwriting_each_other() {
    let fixture = Fixture::new("interleave");
    let game = fixture.launch().unwrap();
    wait_for_exit(&game);
    let log = fixture.log();
    let lines: Vec<&str> = log.lines().collect();
    for index in 0..50 {
        for stream in ["stdout", "stderr"] {
            let line = format!("{stream} line {index}");
            assert!(lines.contains(&line.as_str()), "lost {line}: {log}");
        }
    }
    assert!(lines.contains(&"stderr after ready"), "{log}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(fixture.log_path())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

fn the_spawn_carries_the_session_only_on_stdin() {
    let fixture = Fixture::new("report-spawn");
    let game = fixture.launch().unwrap();
    wait_for_exit(&game);
    let log = fixture.log();
    assert!(log.contains("argv=[\"play\"]\n"), "{log}");
    assert!(log.contains("env-session-hits=0\n"), "{log}");
    assert_no_session(&log);

    let ticket = fs::read_to_string(fixture.game().join("stub-ticket")).unwrap();
    assert!(ticket.ends_with('\n') && ticket.matches('\n').count() == 1);
    let value: serde_json::Value = serde_json::from_str(&ticket).unwrap();
    assert_eq!(value["session_id"], SESSION);
    assert_eq!(value["install_root"], fixture.game().to_str().unwrap());
    // The child runs in the install root: it found its behaviour file by a relative path.

    let own: Vec<String> = std::env::vars_os()
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .collect();
    let child = fs::read_to_string(fixture.game().join("stub-env-names")).unwrap();
    for name in child.lines() {
        assert!(
            own.iter().any(|known| known == name) || name == "__CF_USER_TEXT_ENCODING",
            "the launcher added {name} to the client environment"
        );
    }
    #[cfg(unix)]
    {
        let group: i32 = fs::read_to_string(fixture.game().join("stub-pgrp"))
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(group, i32::try_from(game.pid).unwrap(), "not detached");
    }
}

fn a_session_the_client_prints_is_redacted_from_the_failure() {
    for behaviour in ["echo-session exit", "echo-session error"] {
        let fixture = Fixture::new(behaviour);
        let failure = fixture.failure();
        assert!(failure.detail.contains("[REDACTED]"), "{failure:?}");
        assert_no_session(&failure.detail);
        assert_no_session(&failure.to_string());
        assert_no_session(&format!("{:?}", LaunchError::NativeClient(failure)));
    }
}

fn a_client_that_never_reads_the_ticket_is_judged_by_its_readiness_line() {
    let fixture = Fixture::new("closes-stdin");
    let game = fixture.launch().unwrap();
    wait_for_exit(&game);
    assert_eq!(game.exit_code(), Some(0));
}

fn a_failed_gate_or_a_missing_client_stops_before_the_session_check() {
    let fixture = Fixture::new("success 0");
    let stub = std::env::current_exe().unwrap();
    let result = fixture.launch_with(5, Some(&stub), DEADLINE, || {
        panic!("a failed gate reached the session check")
    });
    assert!(matches!(
        result,
        Err(LaunchError::NativeInstallGate {
            missing: 0,
            mismatched: 1
        })
    ));
    let result = fixture.launch_with(4, None, DEADLINE, || {
        panic!("a missing client reached the session check")
    });
    assert!(matches!(result, Err(LaunchError::MissingNativeClient(_))));
    assert!(!fixture.spawned());
}

fn only_a_rejected_session_stops_the_spawn() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let stub = std::env::current_exe().unwrap();
    for (status, spawns) in [(401, false), (200, true), (500, true)] {
        let server = MockServer::start();
        let current = server.mock(|when, then| {
            when.method(GET)
                .path("/api/v1/sessions/current")
                .header("authorization", format!("Bearer {SESSION}"));
            then.status(status);
        });
        let client = AuthClient::new(&format!("{}/api/v1", server.base_url())).unwrap();
        let fixture = Fixture::new("success 0");
        fs::write(fixture.game().join("release"), b"").unwrap();
        let result = fixture.launch_with(4, Some(&stub), DEADLINE, || {
            assert!(!fixture.spawned(), "the client started before the check");
            runtime.block_on(client.validate_session(SESSION))
        });
        current.assert();
        match result {
            Ok(game) => {
                assert!(spawns, "{status}");
                wait_for_exit(&game);
            }
            Err(error) => {
                assert!(!spawns, "{status}: {error}");
                assert!(matches!(error, LaunchError::SessionRejected), "{error:?}");
                assert!(!fixture.spawned());
            }
        }
    }
}

/// `cargo test` hands its name filter and flags to this binary. No test name may hold the stub
/// argument, or the filtered run below would start itself again.
fn the_harness_takes_libtest_arguments() {
    let empty = tempfile::tempdir().unwrap();
    let run = |args: &[&str], cwd: &Path| {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(args)
            .current_dir(cwd)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.status.success(), "{args:?}: {output:?}");
        text
    };
    // A name filter that equals the stub argument is still a filter without a behaviour file.
    assert!(run(&["play"], empty.path()).contains("test result: ok. 0 passed"));
    // With one, only the bare argument is the stub.
    fs::write(empty.path().join(BEHAVIOUR_FILE), "silent 7").unwrap();
    assert!(run(&["play", "--list"], empty.path()).is_empty());

    let listed = |args: &[&str]| run(args, empty.path()).lines().count();
    let skipped = "each_launch_rotates_the_previous_log";
    assert_eq!(listed(&["--list"]), TESTS.len());
    assert_eq!(listed(&["--list", "--skip", skipped]), TESTS.len() - 1);
    assert_eq!(
        listed(&["--list", &format!("--skip={skipped}")]),
        TESTS.len() - 1
    );
    assert_eq!(
        listed(&["--list", "--exact", "--skip", "each_launch"]),
        TESTS.len()
    );
}

macro_rules! tests {
    ($($name:ident),* $(,)?) => {
        const TESTS: &[(&str, fn())] = &[$((stringify!($name), $name)),*];
    };
}

tests!(
    success_returns_the_client_pid_and_records_each_exit_code,
    each_error_code_fails_the_launch_in_its_own_area,
    an_exit_without_a_line_maps_by_exit_code_and_keeps_the_tail,
    the_deadline_kills_and_reaps_a_silent_client,
    each_launch_rotates_the_previous_log,
    both_streams_share_one_log_without_overwriting_each_other,
    the_spawn_carries_the_session_only_on_stdin,
    a_session_the_client_prints_is_redacted_from_the_failure,
    a_client_that_never_reads_the_ticket_is_judged_by_its_readiness_line,
    a_failed_gate_or_a_missing_client_stops_before_the_session_check,
    only_a_rejected_session_stops_the_spawn,
    the_harness_takes_libtest_arguments,
);

/// The part of the libtest command line that `cargo test` users pass: a name filter, `--skip`,
/// `--exact`, `--list`, `--ignored` (there are no ignored cases) and flags with no effect here.
fn run_tests(args: &[String]) {
    let mut filters = Vec::new();
    let mut skips = Vec::new();
    let (mut exact, mut list, mut only_ignored) = (false, false, false);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--exact" => exact = true,
            "--list" => list = true,
            "--ignored" => only_ignored = true,
            "--skip" => skips.extend(args.next().cloned()),
            "--test-threads" | "--format" | "--color" => {
                args.next();
            }
            flag if flag.starts_with("--skip=") => skips.push(flag["--skip=".len()..].to_owned()),
            flag if flag.starts_with('-') => {}
            filter => filters.push(filter.to_owned()),
        }
    }
    let matches = |name: &str, filter: &String| {
        if exact {
            name == filter
        } else {
            name.contains(filter.as_str())
        }
    };
    let selected = TESTS.iter().filter(|(name, _)| {
        !only_ignored
            && (filters.is_empty() || filters.iter().any(|filter| matches(name, filter)))
            && !skips.iter().any(|skip| matches(name, skip))
    });
    let mut passed = 0;
    for (name, test) in selected {
        if list {
            println!("{name}: test");
            continue;
        }
        println!("test {name} ...");
        // A panic ends the process with a failure status, as a failed test should.
        test();
        println!("test {name} ok");
        passed += 1;
    }
    if !list {
        println!("test result: ok. {passed} passed");
    }
}
