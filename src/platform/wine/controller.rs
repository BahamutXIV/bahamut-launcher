//! SDL runs in Wine's Unix winebus driver, not in the Linux launcher or a Windows SDL DLL.
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::WineRuntime;
use crate::config::{dirs, retail_pad::PadCandidate};

const HELPER_NAME: &str = "bahamut-input-probe.exe";
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const PROBE_POLL_INTERVAL: Duration = Duration::from_millis(25);
const MAX_PROBE_BYTES: u64 = 16 * 1024;
const MAX_CONTROLLERS: usize = 64;

pub(super) fn configure_environment(cmd: &mut Command) {
    // Steam may otherwise hide its virtual Xbox pad from SDL. Respect explicit
    // overrides and preserve all inherited Steam mappings and device filters.
    for (name, value) in [
        ("SDL_GAMECONTROLLER_ALLOW_STEAM_VIRTUAL_GAMEPAD", "1"),
        ("SDL_JOYSTICK_HIDAPI_STEAM", "1"),
    ] {
        if std::env::var_os(name).is_none() {
            cmd.env(name, value);
        }
    }
}

fn run_helper(runtime: &WineRuntime, helper: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new(&runtime.wine_bin);
    runtime.configure_env(&mut cmd, None);
    cmd.arg(helper).args(args);
    run_probe_command(cmd, PROBE_TIMEOUT)
}

fn run_probe_command(mut cmd: Command, timeout: Duration) -> Result<String, String> {
    // A regular file cannot fill a pipe or wait for EOF from an inherited Wine
    // handle after the helper exits. The anonymous file is removed automatically.
    let mut capture = tempfile::tempfile().map_err(|e| e.to_string())?;
    cmd.stdin(Stdio::null())
        .stdout(capture.try_clone().map_err(|e| e.to_string())?)
        .stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(PROBE_POLL_INTERVAL),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(match result {
                    Err(error) => format!("could not wait for controller probe: {error}"),
                    _ => format!(
                        "controller probe timed out after {} ms",
                        timeout.as_millis()
                    ),
                });
            }
        }
    };
    if !status.success() {
        return Err(format!("controller probe exited {status}"));
    }
    capture
        .seek(SeekFrom::Start(0))
        .map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    capture
        .take(MAX_PROBE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_PROBE_BYTES {
        return Err("controller probe output exceeded its size limit".into());
    }
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

fn helper_path() -> Result<PathBuf, String> {
    let helper = dirs::install_root()
        .map_err(|e| e.to_string())?
        .join(HELPER_NAME);
    if !helper.is_file() {
        return Err(format!("packaged {HELPER_NAME} is missing"));
    }
    Ok(helper)
}

pub(super) fn configure(runtime: &WineRuntime) -> Result<(), String> {
    configure_helper(runtime, &helper_path()?)
}

fn configure_helper(runtime: &WineRuntime, helper: &Path) -> Result<(), String> {
    let configuration = run_helper(runtime, helper, &["--configure"])?;
    if configuration.lines().any(|line| line == "settings-changed") {
        tracing::info!(
            "Wine SDL settings updated; an already-running prefix must close and relaunch to reload winebus"
        );
    }
    Ok(())
}

pub(crate) fn probe(runtime: &WineRuntime) -> Result<(PathBuf, Vec<PadCandidate>), String> {
    let helper = helper_path()?;
    configure_helper(runtime, &helper)?;
    let output = run_helper(runtime, &helper, &[])?;
    parse_probe(&runtime.prefix, &output)
}

fn parse_probe(prefix: &Path, output: &str) -> Result<(PathBuf, Vec<PadCandidate>), String> {
    let mut lines = output.lines();
    let documents = lines
        .next()
        .and_then(|line| line.strip_prefix("documents "))
        .ok_or("probe did not return the Wine Documents folder")?;
    let user_dir = dos_path(prefix, documents)?.join("My Games/FINAL FANTASY XIV");
    let mut pads = Vec::new();
    while let Some(line) = lines.next() {
        if line == "complete" {
            return if lines.next().is_none() {
                Ok((user_dir, pads))
            } else {
                Err("unexpected output after controller probe completion".into())
            };
        }
        if pads.len() >= MAX_CONTROLLERS {
            return Err("invalid probe record".into());
        }
        pads.push(parse_pad(line)?);
    }
    Err("incomplete controller probe".into())
}

fn parse_pad(line: &str) -> Result<PadCandidate, String> {
    let fields: Vec<_> = line.split_whitespace().collect();
    let ["pad", vendor, product, index, guid, route] = fields.as_slice() else {
        return Err("invalid probe record".into());
    };
    let hex = guid.as_bytes();
    if hex.len() != 32 || !hex.iter().all(u8::is_ascii_hexdigit) {
        return Err("invalid probe GUID".into());
    }
    let mut instance = [0; 16];
    for (slot, pair) in instance.iter_mut().zip(hex.as_chunks::<2>().0) {
        // Each pair has already been checked to contain two ASCII hex digits.
        *slot = u8::from_str_radix(std::str::from_utf8(pair).map_err(|e| e.to_string())?, 16)
            .map_err(|e| e.to_string())?;
    }
    Ok(PadCandidate {
        vendor: u16::from_str_radix(vendor, 16).map_err(|e| e.to_string())?,
        product: u16::from_str_radix(product, 16).map_err(|e| e.to_string())?,
        index: index.parse::<u32>().map_err(|e| e.to_string())?,
        instance,
        // SDL mapping retains Valve, Sony, Nintendo, etc. IDs. The &IG_
        // interface marker reported by the helper establishes the input route.
        xinput_route: match *route {
            "xinput" => true,
            "directinput" => false,
            _ => return Err("invalid probe input route".into()),
        },
    })
}

fn dos_path(prefix: &Path, path: &str) -> Result<PathBuf, String> {
    let bytes = path.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || &bytes[1..3] != b":\\" {
        return Err("unsupported Wine Documents path".into());
    }
    let drive = format!("{}:", (bytes[0] as char).to_ascii_lowercase());
    let root = prefix.join("dosdevices").join(drive);
    let mut result = fs::canonicalize(root).map_err(|e| e.to_string())?;
    for part in path[3..].split('\\') {
        if part == ".." || part.contains('/') {
            return Err("invalid Wine Documents path".into());
        }
        if !part.is_empty() && part != "." {
            result.push(part);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn probe_capture_accepts_success_and_rejects_failure_and_excess_output() {
        let timeout = Duration::from_secs(5);
        assert_eq!(
            run_probe_command(shell("printf 'complete\\n'"), timeout).unwrap(),
            "complete\n"
        );
        assert!(
            run_probe_command(shell("exit 7"), timeout)
                .unwrap_err()
                .contains("exited")
        );
        // This exceeds both the protocol limit and a small pipe's capacity.
        assert!(
            run_probe_command(shell("printf '%020000d' 0"), timeout)
                .unwrap_err()
                .contains("size limit")
        );
    }

    #[test]
    fn probe_timeout_returns_promptly_for_a_stalled_helper() {
        let started = Instant::now();
        let error =
            run_probe_command(shell("exec sleep 30"), Duration::from_millis(50)).unwrap_err();
        assert!(error.contains("timed out"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn probe_requires_one_complete_response_with_at_most_64_controllers() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("dosdevices")).unwrap();
        symlink("/", dir.path().join("dosdevices/z:")).unwrap();
        let record = "pad 28de 1302 0 d2f648bb1bc3f1118001444553540000 xinput\n";
        let full = format!("documents Z:\\tmp\n{}complete\n", record.repeat(64));
        assert_eq!(parse_probe(dir.path(), &full).unwrap().1.len(), 64);
        let overflow = format!("documents Z:\\tmp\n{}complete\n", record.repeat(65));
        assert!(parse_probe(dir.path(), &overflow).is_err());
        assert!(parse_probe(dir.path(), &(full + record)).is_err());
    }

    #[test]
    fn live_enumeration_uses_wine_identity_and_documents_even_without_host_pad() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path().join("drive_c");
        fs::create_dir(&c).unwrap();
        fs::create_dir(dir.path().join("dosdevices")).unwrap();
        symlink("../drive_c", dir.path().join("dosdevices/c:")).unwrap();
        let (user, pads) = parse_probe(dir.path(),
            "documents C:\\users\\Player Name\\Documents\r\npad 045e 028e 0 d2f648bb1bc3f1118001444553540000 xinput\r\ncomplete\r\n").unwrap();
        assert_eq!(
            user,
            c.join("users/Player Name/Documents/My Games/FINAL FANTASY XIV")
        );
        assert_eq!(pads.len(), 1);
        assert!(pads[0].xinput_route);
        assert_eq!(pads[0].instance[0], 0xd2);
        let outcome = crate::platform::controller_setup::prepare_live(&user, &pads, None);
        assert!(matches!(
            outcome,
            crate::platform::controller_setup::PadSetupOutcome::Written { .. }
        ));
        assert!(user.join("config.pad").exists());
    }

    #[test]
    fn valve_xinput_interface_repairs_an_existing_unassigned_game_mapping() {
        use crate::config::retail_pad::{self, PadWriteKind};
        use crate::platform::controller_setup::{PadSetupOutcome, prepare_live};

        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("dosdevices")).unwrap();
        symlink(dir.path(), dir.path().join("dosdevices/z:")).unwrap();
        let (user, pads) = parse_probe(dir.path(),
            "documents Z:\\Documents\npad 28de 1302 0 d2f648bb1bc3f1118001444553540000 xinput\ncomplete\n").unwrap();
        assert!(pads[0].xinput_route);
        // Reproduce the previous release: the identity is correct, but its
        // Valve VID caused all 24 bindings to be left unassigned.
        let mut misclassified = pads[0];
        misclassified.xinput_route = false;
        let existing = retail_pad::fresh_image(&misclassified);
        fs::create_dir_all(&user).unwrap();
        fs::write(user.join("config.pad"), &existing).unwrap();
        assert_eq!(
            prepare_live(&user, &pads, None),
            PadSetupOutcome::Written {
                kind: PadWriteKind::MapRepaired,
                map_written: true,
            }
        );
        let updated = fs::read(user.join("config.pad")).unwrap();
        let fields = retail_pad::decode_fields(&updated).unwrap();
        assert_eq!(fields.assigned, 24);
        assert!(fields.preset_xinput);
        assert_eq!(fs::read(user.join("config.pad.bak")).unwrap(), existing);
        assert_eq!(prepare_live(&user, &pads, None), PadSetupOutcome::Unchanged);
    }

    #[test]
    fn xbox_product_without_an_xinput_interface_does_not_get_xinput_bindings() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("dosdevices")).unwrap();
        symlink("/", dir.path().join("dosdevices/z:")).unwrap();
        let (_, pads) = parse_probe(dir.path(),
            "documents Z:\\tmp\npad 045e 028e 0 d2f648bb1bc3f1118001444553540000 directinput\ncomplete\n").unwrap();
        assert!(!pads[0].xinput_route);
    }

    #[test]
    fn active_switch_controller_replaces_a_still_attached_saved_steam_device() {
        use crate::config::retail_pad::{self, PadSelection, PadWriteKind};
        use crate::platform::controller_setup::{PadSetupOutcome, prepare_live};
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("dosdevices")).unwrap();
        symlink(dir.path(), dir.path().join("dosdevices/z:")).unwrap();
        // Reproduce the observed Wine device list from the failed PowerA launch.
        let (user, pads) = parse_probe(
            dir.path(),
            concat!(
                "documents Z:\\Documents\n",
                "pad 20d6 a713 0 11111111111111111111111111111111 xinput\n",
                "pad 28de 11ff 0 22222222222222222222222222222222 xinput\n",
                "complete\n"
            ),
        )
        .unwrap();
        let existing = retail_pad::fresh_image(&pads[1]);
        fs::create_dir_all(&user).unwrap();
        fs::write(user.join("config.pad"), &existing).unwrap();
        assert_eq!(
            prepare_live(&user, &pads, Some(pads[0].device_id())),
            PadSetupOutcome::Written {
                kind: PadWriteKind::IdentityRepaired,
                map_written: false
            }
        );
        let updated = fs::read(user.join("config.pad")).unwrap();
        assert_eq!(
            retail_pad::decode_selection(Some(&updated)),
            PadSelection::Selected(pads[0].identity())
        );
        assert!(retail_pad::decode_fields(&updated).unwrap().preset_xinput);
        assert_eq!(fs::read(user.join("config.pad.bak")).unwrap(), existing);
    }

    #[test]
    fn empty_live_list_is_success_and_does_not_resurrect_cached_devices() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("dosdevices")).unwrap();
        symlink("/", dir.path().join("dosdevices/z:")).unwrap();
        let (_, pads) = parse_probe(dir.path(), "documents Z:\\tmp\ncomplete\n").unwrap();
        assert!(pads.is_empty());
    }

    #[test]
    fn malformed_or_truncated_results_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("dosdevices")).unwrap();
        symlink("/", dir.path().join("dosdevices/z:")).unwrap();
        for suffix in [
            "",
            "pad 045e 028e 0 nonsense\ncomplete\n",
            "pad 045e 028e 0 éééééééééééééééé\ncomplete\n",
            "pad 28de 1302 0 d2f648bb1bc3f1118001444553540000 unknown\ncomplete\n",
        ] {
            assert!(parse_probe(dir.path(), &format!("documents Z:\\tmp\n{suffix}")).is_err());
        }
        assert!(dos_path(dir.path(), "Z:\\..\\etc").is_err());
        assert!(dos_path(dir.path(), "\\\\server\\share").is_err());
    }
}
