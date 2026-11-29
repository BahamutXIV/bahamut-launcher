//! Native client launch: the ticket planner here, and the spawn and launch sequence in
//! [`launch`]. See `docs/handshake.md`, "Native client hand-off".

use std::ffi::OsString;
use std::net::Ipv6Addr;
use std::path::{Path, PathBuf};

use serde::Serialize;
use zeroize::Zeroizing;

use crate::config::preferences::DisplayMode;
use crate::extensions::{NATIVE_EXTENSION_NAMES, NativeExtensions};
use crate::launcher::launch_args::SESSION_ID_LEN;
use crate::profiles::ServerProfile;

mod launch;
pub use launch::{
    NATIVE_CLIENT_FILE_NAME, NATIVE_LOG_FILE_NAME, NATIVE_PREVIOUS_LOG_FILE_NAME,
    NATIVE_READINESS_DEADLINE, NativeClientFailure, NativeFailureArea, NativeLaunchRequest,
    launch_native, native_log_path, resolve_native_client, spawn_native_client,
};

pub const NATIVE_TICKET_SCHEMA: u32 = 1;
/// The whole ticket stream, line terminator included.
pub const NATIVE_TICKET_MAX_BYTES: usize = 64 * 1024;
/// The native client's only launcher argument. The ticket arrives on stdin.
pub const NATIVE_CLIENT_ARGUMENT: &str = "play";

const TICKET_LANGUAGE: &str = "en-us";
const TICKET_REGION: u32 = 2;
const AUTH_KIND: &str = "bahamut";

// The limits the native client's intake enforces. A longer value is refused, never shortened.
const NAME_MAX_BYTES: usize = 128;
const HOST_MAX_BYTES: usize = 253;
const BASE_URL_MAX_BYTES: usize = 512;
const MONITOR_MAX_BYTES: usize = 256;

/// Everything the ticket is built from except the session id, which is passed separately so no
/// stored value holds it.
pub struct NativeTicketInput<'a> {
    pub client_path: &'a Path,
    pub profile: &'a ServerProfile,
    pub install_root: &'a Path,
    pub user_root: &'a Path,
    pub state_root: &'a Path,
    pub shipped_root: &'a Path,
    pub display_mode: DisplayMode,
    /// Sent only in borderless mode.
    pub borderless_monitor: Option<&'a str>,
    pub extensions: &'a NativeExtensions,
}

/// One planned spawn. It deliberately has no `Debug`: the ticket holds the session id.
pub struct NativeLaunchPlan {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub current_dir: PathBuf,
    /// One JSON object and a line feed, for the client's stdin.
    pub ticket: Zeroizing<Vec<u8>>,
}

/// Messages name a field and a rule, never a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NativePlanError {
    #[error("the native launch ticket field {field} {rule}")]
    Invalid {
        field: &'static str,
        rule: &'static str,
    },
    #[error("the native launch ticket is longer than {NATIVE_TICKET_MAX_BYTES} bytes")]
    TooLong,
}

#[derive(Serialize)]
struct Ticket<'a> {
    schema: u32,
    server: Server<'a>,
    session_id: &'a str,
    language: &'static str,
    region: u32,
    install_root: &'a str,
    user_root: &'a str,
    state_root: &'a str,
    shipped_root: &'a str,
    overlay_roots: Vec<&'a str>,
    display: Display<'a>,
    extensions: &'a std::collections::BTreeMap<&'static str, String>,
}

#[derive(Serialize)]
struct Server<'a> {
    name: &'a str,
    lobby_host: &'a str,
    lobby_port: u16,
    auth: Auth<'a>,
}

#[derive(Serialize)]
struct Auth<'a> {
    kind: &'static str,
    base_url: &'a str,
}

#[derive(Serialize)]
struct Display<'a> {
    mode: DisplayMode,
    borderless_monitor: &'a str,
}

/// Validate the input against the client's limits and build the spawn. Nothing is touched on disk.
pub fn plan_native_launch(
    input: &NativeTicketInput<'_>,
    session_id: &str,
) -> Result<NativeLaunchPlan, NativePlanError> {
    path_text("native_client_path", input.client_path)?;
    let profile = input.profile;
    bounded_text("server.name", &profile.display_name, NAME_MAX_BYTES)?;
    let lobby_host = profile.lobby_address();
    check_host(lobby_host)?;
    if profile.lobby_port == 0 {
        return Err(invalid("server.lobby_port", "must not be 0"));
    }
    let base_url = profile.api_base();
    bounded_text("server.auth.base_url", &base_url, BASE_URL_MAX_BYTES)?;
    if session_id.len() != SESSION_ID_LEN || !session_id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("session_id", "must be 56 hexadecimal digits"));
    }
    let borderless_monitor = match input.display_mode {
        DisplayMode::Borderless => input.borderless_monitor.unwrap_or_default(),
        DisplayMode::Windowed | DisplayMode::FullScreen => "",
    };
    bounded_text(
        "display.borderless_monitor",
        borderless_monitor,
        MONITOR_MAX_BYTES,
    )?;
    let extensions = &input.extensions.values;
    if extensions.len() != NATIVE_EXTENSION_NAMES.len()
        || !NATIVE_EXTENSION_NAMES
            .iter()
            .all(|name| extensions.contains_key(name))
    {
        return Err(invalid("extensions", "must hold exactly the native names"));
    }
    if extensions.values().any(|value| value.contains('\0')) {
        return Err(invalid("extensions", "holds a NUL byte"));
    }
    let overlay_roots = input
        .extensions
        .dat_roots
        .iter()
        .map(|root| path_text("overlay_roots", root))
        .collect::<Result<Vec<_>, _>>()?;

    let ticket = Ticket {
        schema: NATIVE_TICKET_SCHEMA,
        server: Server {
            name: &profile.display_name,
            lobby_host,
            lobby_port: profile.lobby_port,
            auth: Auth {
                kind: AUTH_KIND,
                base_url: &base_url,
            },
        },
        session_id,
        language: TICKET_LANGUAGE,
        region: TICKET_REGION,
        install_root: path_text("install_root", input.install_root)?,
        user_root: path_text("user_root", input.user_root)?,
        state_root: path_text("state_root", input.state_root)?,
        shipped_root: path_text("shipped_root", input.shipped_root)?,
        overlay_roots,
        display: Display {
            mode: input.display_mode,
            borderless_monitor,
        },
        extensions,
    };
    // Sized up front so serialization does not leave reallocated copies of the session id.
    let mut bytes = Zeroizing::new(Vec::with_capacity(NATIVE_TICKET_MAX_BYTES));
    serde_json::to_writer(&mut *bytes, &ticket)
        .map_err(|_| invalid("ticket", "could not be serialized"))?;
    bytes.push(b'\n');
    if bytes.len() > NATIVE_TICKET_MAX_BYTES {
        return Err(NativePlanError::TooLong);
    }
    Ok(NativeLaunchPlan {
        program: input.client_path.to_path_buf(),
        args: vec![NATIVE_CLIENT_ARGUMENT.into()],
        current_dir: input.install_root.to_path_buf(),
        ticket: bytes,
    })
}

fn invalid(field: &'static str, rule: &'static str) -> NativePlanError {
    NativePlanError::Invalid { field, rule }
}

fn bounded_text(field: &'static str, text: &str, max: usize) -> Result<(), NativePlanError> {
    if text.len() > max {
        return Err(invalid(field, "is too long"));
    }
    if text.chars().any(char::is_control) {
        return Err(invalid(field, "holds a control character"));
    }
    Ok(())
}

fn path_text<'a>(field: &'static str, path: &'a Path) -> Result<&'a str, NativePlanError> {
    match path.to_str() {
        Some(text) if path.is_absolute() && !text.chars().any(char::is_control) => Ok(text),
        _ => Err(invalid(
            field,
            "must be an absolute UTF-8 path without control characters",
        )),
    }
}

fn check_host(host: &str) -> Result<(), NativePlanError> {
    let name = !host.is_empty()
        && host.len() <= HOST_MAX_BYTES
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
    let bare = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);
    if name || bare.parse::<Ipv6Addr>().is_ok() {
        return Ok(());
    }
    Err(invalid(
        "server.lobby_host",
        "must be an ASCII host name or an IP address",
    ))
}

#[cfg(test)]
mod tests;
