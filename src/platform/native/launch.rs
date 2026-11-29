//! Spawning the native client, reading its readiness line, and the order a native Play runs in.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use crate::auth::client::SessionValidation;
use crate::config::extension_config::{DatsConfig, ExtensionsConfig};
use crate::config::preferences::{DisplayMode, ScreenshotSettings};
use crate::content::manifest::InstallFile;
use crate::extensions::{ExtensionLayout, HelperErrorCode, HelperFailure, native_extension_values};
use crate::install_check::stat_gate;
use crate::platform::log_lines::LogLines;
use crate::platform::{LaunchError, LaunchedGame};
use crate::profiles::ServerProfile;

use super::{NativeLaunchPlan, NativePlanError, NativeTicketInput, plan_native_launch};

/// The packaged client beside the other shipped files.
pub const NATIVE_CLIENT_FILE_NAME: &str = if cfg!(windows) {
    "bahamut-client.exe"
} else {
    "bahamut-client"
};

/// The client's stdout and stderr, under `<state-root>/logs/client/`.
pub const NATIVE_LOG_FILE_NAME: &str = "bahamut-client.log";
pub const NATIVE_PREVIOUS_LOG_FILE_NAME: &str = "bahamut-client.previous.log";

/// Launcher-side deadline for the client's first `SUCCESS` or `ERROR` line.
pub const NATIVE_READINESS_DEADLINE: Duration = Duration::from_secs(90);

const READINESS_POLL_INTERVAL: Duration = Duration::from_millis(100);
/// Redaction runs over this much of the log end, so the shorter tail cut from the result never
/// starts inside an unredacted session id.
const TAIL_WINDOW_BYTES: u64 = 64 * 1024;
const TAIL_MAX_BYTES: usize = 4 * 1024;

/// Which launcher message a failed native start belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeFailureArea {
    Preparation,
    RepairRequired,
    Extensions,
    Other,
}

/// The client was spawned and did not report `SUCCESS`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the native client did not start: {detail}")]
pub struct NativeClientFailure {
    /// The code of the client's `ERROR` line, if it wrote one.
    pub code: Option<HelperErrorCode>,
    /// The exit code of a client that ended without a readiness line.
    pub exit_code: Option<i32>,
    /// Redacted `ERROR` detail or log tail.
    pub detail: String,
}

impl NativeClientFailure {
    /// An `ERROR` code decides; without a line the exit codes 2, 3 and 4 decide.
    pub fn area(&self) -> NativeFailureArea {
        match (self.code, self.exit_code) {
            (Some(HelperErrorCode::InvalidHandoff), _) | (None, Some(2)) => {
                NativeFailureArea::Preparation
            }
            (Some(HelperErrorCode::ClientCheckFailed | HelperErrorCode::InstallGateFailed), _)
            | (None, Some(3)) => NativeFailureArea::RepairRequired,
            (Some(HelperErrorCode::StartupScriptRejected), _) | (None, Some(4)) => {
                NativeFailureArea::Extensions
            }
            _ => NativeFailureArea::Other,
        }
    }
}

pub fn native_log_path(state_root: &Path) -> PathBuf {
    state_root
        .join("logs")
        .join("client")
        .join(NATIVE_LOG_FILE_NAME)
}

/// `override_path` (`native_client_path`) replaces the packaged client and must be absolute.
pub fn resolve_native_client(
    override_path: Option<&Path>,
    shipped_root: &Path,
) -> Result<PathBuf, LaunchError> {
    let path = match override_path {
        Some(path) if !path.is_absolute() => {
            return Err(NativePlanError::Invalid {
                field: "native_client_path",
                rule: "must be an absolute path",
            }
            .into());
        }
        Some(path) => path.to_path_buf(),
        None => shipped_root.join(NATIVE_CLIENT_FILE_NAME),
    };
    if !path.is_file() {
        return Err(LaunchError::MissingNativeClient(path));
    }
    Ok(path)
}

/// Everything a native Play reads, as explicit values.
pub struct NativeLaunchRequest<'a> {
    pub profile: &'a ServerProfile,
    /// The game install, which the client only reads.
    pub game_dir: &'a Path,
    /// The directory that holds `config.sys`.
    pub user_root: &'a Path,
    /// Its install root is the ticket's shipped root, and its state root holds the client log.
    pub layout: &'a ExtensionLayout,
    pub display_mode: DisplayMode,
    pub borderless_monitor: Option<&'a str>,
    pub client_path_override: Option<&'a Path>,
    /// The shipped final file inventory for the stat gate.
    pub inventory: &'a [InstallFile],
    pub extensions: &'a ExtensionsConfig,
    pub dats: &'a DatsConfig,
    pub screenshot: &'a ScreenshotSettings,
    pub discord_application_id: &'a str,
    pub readiness_deadline: Duration,
}

/// Gate the install, build the extension values and the ticket, revalidate the session, then
/// spawn. `check_session` runs immediately before the spawn; only a rejected session stops it.
pub fn launch_native(
    request: &NativeLaunchRequest<'_>,
    session_id: &str,
    check_session: impl FnOnce() -> SessionValidation,
) -> Result<LaunchedGame, LaunchError> {
    let gate = stat_gate(request.game_dir, request.inventory);
    if !gate.passed() {
        return Err(LaunchError::NativeInstallGate {
            missing: gate.missing,
            mismatched: gate.mismatched,
        });
    }
    let layout = request.layout;
    let extensions = native_extension_values(
        layout,
        request.extensions,
        request.dats,
        request.screenshot,
        request.discord_application_id,
    )?;
    let client_path = resolve_native_client(request.client_path_override, &layout.install_root)?;
    let plan = plan_native_launch(
        &NativeTicketInput {
            client_path: &client_path,
            profile: request.profile,
            install_root: request.game_dir,
            user_root: request.user_root,
            state_root: &layout.state_root,
            shipped_root: &layout.install_root,
            display_mode: request.display_mode,
            borderless_monitor: request.borderless_monitor,
            extensions: &extensions,
        },
        session_id,
    )?;
    if check_session() == SessionValidation::Invalid {
        return Err(LaunchError::SessionRejected);
    }
    spawn_native_client(
        plan,
        session_id,
        &native_log_path(&layout.state_root),
        request.readiness_deadline,
    )
}

/// Spawn the planned client with the ticket on stdin and both output streams in `log_path`, and
/// return once it reports `SUCCESS`. `session_id` is used only to redact the log tail.
pub fn spawn_native_client(
    plan: NativeLaunchPlan,
    session_id: &str,
    log_path: &Path,
    readiness_deadline: Duration,
) -> Result<LaunchedGame, LaunchError> {
    let log = create_log(log_path).map_err(|source| LaunchError::Io {
        context: "opening the native client log",
        source,
    })?;
    // One open file for both streams: two separate opens would overwrite each other.
    let stderr_log = log.try_clone().map_err(|source| LaunchError::Io {
        context: "cloning the native client log",
        source,
    })?;
    let mut protocol = File::open(log_path).map_err(|source| LaunchError::Io {
        context: "reading the native client log",
        source,
    })?;
    let mut command = Command::new(&plan.program);
    command
        .args(&plan.args)
        .current_dir(&plan.current_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(stderr_log));
    detach(&mut command);
    tracing::info!(
        client = %plan.program.display(),
        log = %log_path.display(),
        "spawning the native client"
    );
    let mut child = command.spawn().map_err(|source| LaunchError::Io {
        context: "launching the native client",
        source,
    })?;
    // Written from its own thread: a client that never reads stdin must not hang Play.
    send_ticket(&mut child, plan.ticket);
    let pid = child.id();
    if let Err(mut failure) = await_readiness(
        &mut child,
        &mut protocol,
        log_path,
        session_id,
        readiness_deadline,
    ) {
        failure.detail = redact(&failure.detail, session_id);
        reap_in_background(child);
        return Err(LaunchError::NativeClient(failure));
    }
    tracing::info!(pid, log = %log_path.display(), "native client is ready");

    let (game, exited, exit_code) = LaunchedGame::pending_with_exit_code(pid);
    let log_path = log_path.to_path_buf();
    let session = Zeroizing::new(session_id.to_owned());
    if let Err(error) = std::thread::Builder::new()
        .name("bahamut-native-session".to_owned())
        .spawn(move || match child.wait() {
            Ok(status) => {
                report_exit(status, &log_path, &session);
                if let Some(code) = status.code() {
                    let _ = exit_code.set(code);
                }
                let _ = exited.send(());
            }
            Err(error) => tracing::error!(%error, "waiting on the native client failed"),
        })
    {
        tracing::error!(%error, "could not start the native client monitor");
    }
    Ok(game)
}

/// Rotate the previous log and create a new one that only the user can read.
fn create_log(path: &Path) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(parent)?;
    }
    let previous = path.with_file_name(NATIVE_PREVIOUS_LOG_FILE_NAME);
    match fs::rename(path, &previous) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// The client outlives the launcher, which may close once the client is ready.
fn detach(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS};
        command.creation_flags(DETACHED_PROCESS.0 | CREATE_NEW_PROCESS_GROUP.0);
    }
}

/// Write the ticket and close stdin. A write error is only logged: the readiness result says
/// what happened to the client.
fn send_ticket(child: &mut Child, ticket: Zeroizing<Vec<u8>>) {
    let Some(mut stdin) = child.stdin.take() else {
        return;
    };
    if let Err(error) = std::thread::Builder::new()
        .name("bahamut-native-ticket".to_owned())
        .spawn(move || {
            if let Err(error) = stdin.write_all(&ticket) {
                tracing::warn!(%error, "the native client did not take the whole launch ticket");
            }
        })
    {
        tracing::error!(%error, "could not start the launch ticket writer");
    }
}

/// Poll the log for the first `SUCCESS` or `ERROR` line, an early exit, or the deadline. The
/// deadline and a log read failure kill the client. The returned detail is not yet redacted.
fn await_readiness(
    child: &mut Child,
    protocol: &mut File,
    log_path: &Path,
    session_id: &str,
    deadline: Duration,
) -> Result<(), NativeClientFailure> {
    let mut lines = LogLines::named("native client");
    let started = Instant::now();
    let silent = |exit_code, summary: String| NativeClientFailure {
        code: None,
        exit_code,
        detail: with_tail(summary, log_path, session_id),
    };
    loop {
        if let Some(result) = lines.scan(protocol, false) {
            if lines.read_failed()
                && let Err(failure) = result
            {
                // The client said nothing and may keep running, so it must not outlive Play.
                let _ = child.kill();
                let _ = child.wait();
                return Err(silent(None, failure.detail));
            }
            return readiness(result, log_path, session_id);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if let Some(result) = lines.scan(protocol, true) {
                    return readiness(result, log_path, session_id);
                }
                return Err(silent(
                    status.code(),
                    format!("it ended with {status} before reporting readiness"),
                ));
            }
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                return Err(silent(None, format!("it could not be polled: {error}")));
            }
        }
        if started.elapsed() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(silent(
                None,
                format!(
                    "it reported neither SUCCESS nor ERROR within {} ms",
                    deadline.as_millis()
                ),
            ));
        }
        std::thread::sleep(READINESS_POLL_INTERVAL);
    }
}

fn readiness(
    result: Result<u32, HelperFailure>,
    log_path: &Path,
    session_id: &str,
) -> Result<(), NativeClientFailure> {
    let Err(failure) = result else {
        return Ok(());
    };
    // The shared line parser words its own faults for the Wine helper.
    let code = (failure.code != HelperErrorCode::Unknown).then_some(failure.code);
    let detail = failure.detail.replace("helper", "client");
    let reported = match code {
        Some(code) => format!("it reported {code:?} {detail}"),
        None => format!("it reported an unrecognized readiness line {detail}"),
    };
    let reported = reported.trim_end().to_owned();
    Err(NativeClientFailure {
        code,
        exit_code: None,
        detail: if detail.is_empty() || code.is_none() {
            with_tail(reported, log_path, session_id)
        } else {
            format!("{reported} (log: {})", log_path.display())
        },
    })
}

fn with_tail(summary: String, log_path: &Path, session_id: &str) -> String {
    let tail = log_tail(log_path, session_id);
    if tail.is_empty() {
        format!("{summary} (log: {})", log_path.display())
    } else {
        format!("{summary} (log: {})\n{tail}", log_path.display())
    }
}

fn log_tail(path: &Path, session_id: &str) -> String {
    let read = || -> io::Result<Vec<u8>> {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(TAIL_WINDOW_BYTES)))?;
        let mut bytes = Vec::new();
        file.take(TAIL_WINDOW_BYTES).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let Ok(bytes) = read() else {
        return String::new();
    };
    let text = redact(&String::from_utf8_lossy(&bytes), session_id);
    let text = text.trim_end();
    let mut start = text.len().saturating_sub(TAIL_MAX_BYTES);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_owned()
}

/// Replace the exact session id in any letter case, then apply the launcher's log redaction.
fn redact(text: &str, session_id: &str) -> String {
    let mut text = text.to_owned();
    if !session_id.is_empty() {
        let needle = session_id.to_ascii_lowercase();
        let mut lower = text.to_ascii_lowercase();
        // ASCII lowercasing keeps byte offsets.
        while let Some(start) = lower.find(&needle) {
            let range = start..start + needle.len();
            text.replace_range(range.clone(), "[REDACTED]");
            lower.replace_range(range, "[redacted]");
        }
    }
    crate::logging::redact_log_text(&text)
}

fn report_exit(status: ExitStatus, log_path: &Path, session_id: &str) {
    if status.success() {
        tracing::info!(%status, "native client exited");
    } else {
        tracing::error!(
            %status,
            log = %log_path.display(),
            tail = %log_tail(log_path, session_id),
            "native client exited with an error"
        );
    }
}

fn reap_in_background(mut child: Child) {
    let _ = std::thread::Builder::new()
        .name("bahamut-native-reaper".to_owned())
        .spawn(move || {
            let _ = child.wait();
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: &str = "0123456789abcdef0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn the_failure_area_follows_the_error_code_then_the_exit_code() {
        use HelperErrorCode as Code;
        use NativeFailureArea as Area;
        for (code, exit_code, area) in [
            (Some(Code::InvalidHandoff), None, Area::Preparation),
            (Some(Code::ClientCheckFailed), None, Area::RepairRequired),
            (Some(Code::InstallGateFailed), None, Area::RepairRequired),
            (Some(Code::StartupScriptRejected), None, Area::Extensions),
            (None, Some(2), Area::Preparation),
            (None, Some(3), Area::RepairRequired),
            (None, Some(4), Area::Extensions),
            (None, Some(1), Area::Other),
            (None, Some(5), Area::Other),
            (None, None, Area::Other),
        ] {
            let failure = NativeClientFailure {
                code,
                exit_code,
                detail: String::new(),
            };
            assert_eq!(failure.area(), area, "{code:?} {exit_code:?}");
        }
    }

    #[test]
    fn a_log_that_cannot_be_read_kills_the_client() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(NATIVE_LOG_FILE_NAME);
        // A write-only handle makes the read itself fail.
        let mut protocol = File::create(&path).unwrap();
        let mut command = if cfg!(windows) {
            let mut command = Command::new("ping");
            command.args(["-n", "60", "127.0.0.1"]);
            command
        } else {
            let mut command = Command::new("sleep");
            command.arg("60");
            command
        };
        let mut child = command.stdout(Stdio::null()).spawn().unwrap();
        let result = await_readiness(
            &mut child,
            &mut protocol,
            &path,
            SESSION,
            Duration::from_secs(30),
        );
        let ended = child.try_wait().unwrap();
        let _ = child.kill();
        let _ = child.wait();
        let failure = result.unwrap_err();
        assert!(ended.is_some(), "the client is still running: {failure:?}");
        assert!(
            failure
                .detail
                .starts_with("reading the native client log: "),
            "{failure:?}"
        );
        assert_eq!(failure.area(), NativeFailureArea::Other);
    }

    #[test]
    fn the_client_override_must_be_absolute_and_present() {
        let temp = tempfile::tempdir().unwrap();
        let shipped = temp.path().join("shipped");
        fs::create_dir(&shipped).unwrap();
        assert!(matches!(
            resolve_native_client(Some(Path::new("relative/client")), &shipped),
            Err(LaunchError::NativePlan(NativePlanError::Invalid {
                field: "native_client_path",
                ..
            }))
        ));
        assert!(matches!(
            resolve_native_client(None, &shipped),
            Err(LaunchError::MissingNativeClient(path))
                if path == shipped.join(NATIVE_CLIENT_FILE_NAME)
        ));
        assert!(matches!(
            resolve_native_client(Some(&shipped), &shipped),
            Err(LaunchError::MissingNativeClient(_))
        ));
        let packaged = shipped.join(NATIVE_CLIENT_FILE_NAME);
        fs::write(&packaged, b"x").unwrap();
        assert_eq!(resolve_native_client(None, &shipped).unwrap(), packaged);
        let other = temp.path().join("other-client");
        fs::write(&other, b"x").unwrap();
        assert_eq!(
            resolve_native_client(Some(&other), &shipped).unwrap(),
            other
        );
    }

    #[test]
    fn the_tail_never_carries_the_session_in_any_case() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(NATIVE_LOG_FILE_NAME);
        let upper = SESSION.to_ascii_uppercase();
        // A session id glued to other hex digits escapes the whole-run rule of the log redaction.
        let body = format!(
            "{}\nstart ab{SESSION}cd then {upper}ff\nlast\n",
            "x".repeat(TAIL_MAX_BYTES)
        );
        fs::write(&path, body).unwrap();
        let tail = log_tail(&path, SESSION);
        assert!(tail.ends_with("last"), "{tail}");
        assert!(tail.len() <= TAIL_MAX_BYTES);
        assert!(!tail.to_ascii_lowercase().contains(SESSION), "{tail}");
        assert!(tail.contains("[REDACTED]"));
    }
}
