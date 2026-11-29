// Bahamut Launcher - companion launcher for the BahamutXIV FFXIV 1.23b
// preservation server.
// Copyright (c) 2026 Aeshur
// Licensed under the MIT License; see LICENSE.md for the full text.
//
// SPDX-License-Identifier: MIT

//! Login and launch require [`InstallState::Ready`]. The verdict depends on the selected
//! [`ClientKind`]: both kinds need the final version and no base-install receipt, retail also
//! needs the client executables, and native needs the `data` and `client` trees. A native Play
//! also runs [`stat_gate`].

use std::path::{Path, PathBuf};

use crate::config::preferences::ClientKind;
use crate::content::check_game_version;
use crate::content::manifest::InstallFile;

/// Present from the base 1.x install; absence means the path is not an FFXIV install.
const BOOT_EXE: &str = "ffxivboot.exe";

/// Present only in the final 1.23b client and required to launch.
const CLIENT_EXE: &str = "ffxivgame.exe";

/// The trees the native client reads.
const NATIVE_TREES: [&str; 2] = ["data", "client"];

/// Install state relative to the 1.23b launch requirement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallState {
    /// No base install exists, or its owned staging receipt is still present.
    NotFound,
    /// A real install that is not the final 1.23b client.
    FoundOutdated {
        /// Trimmed `game.ver` contents for the UI.
        game_version: Option<String>,
    },
    /// `game.ver` records the 1.23b build, and the selected client kind finds what it reads.
    Ready,
}

/// Gate verdict and the directory it was computed against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallStatus {
    pub state: InstallState,
    pub game_dir: Option<PathBuf>,
}

/// Evaluate the 1.23b install gate for an optional game directory. Both arms only stat, apart
/// from reading `game.ver`, because Home polls the verdict.
pub fn check_install(game_dir: Option<&Path>, client_kind: ClientKind) -> InstallStatus {
    match client_kind {
        ClientKind::Retail => check_retail_install(game_dir),
        ClientKind::Native => check_native_install(game_dir),
    }
}

fn check_retail_install(game_dir: Option<&Path>) -> InstallStatus {
    let Some(dir) = game_dir else {
        return InstallStatus {
            state: InstallState::NotFound,
            game_dir: None,
        };
    };
    if !dir.join(BOOT_EXE).is_file() || crate::content::installation_in_progress(dir) {
        return InstallStatus {
            state: InstallState::NotFound,
            game_dir: Some(dir.to_path_buf()),
        };
    }
    let state = if check_game_version(dir) && dir.join(CLIENT_EXE).is_file() {
        InstallState::Ready
    } else {
        InstallState::FoundOutdated {
            game_version: read_game_version(dir),
        }
    };
    InstallStatus {
        state,
        game_dir: Some(dir.to_path_buf()),
    }
}

/// No executable is looked at: the native client reads only the trees and `game.ver`.
fn check_native_install(game_dir: Option<&Path>) -> InstallStatus {
    let state = match game_dir {
        Some(dir)
            if !crate::content::installation_in_progress(dir)
                && NATIVE_TREES.iter().all(|tree| dir.join(tree).is_dir()) =>
        {
            if check_game_version(dir) {
                InstallState::Ready
            } else {
                InstallState::FoundOutdated {
                    game_version: read_game_version(dir),
                }
            }
        }
        _ => InstallState::NotFound,
    };
    InstallStatus {
        state,
        game_dir: game_dir.map(Path::to_path_buf),
    }
}

/// Inventory entries under the native trees that [`stat_gate`] did not accept.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatGate {
    /// Nothing could be statted at the path.
    pub missing: usize,
    /// The path is not a regular file of the inventory length.
    pub mismatched: usize,
}

impl StatGate {
    pub fn passed(&self) -> bool {
        self.missing == 0 && self.mismatched == 0
    }
}

/// Stat every `data/` and `client/` inventory entry. It reads no file content and hashes
/// nothing, and it ignores every other entry.
pub fn stat_gate(game_dir: &Path, inventory: &[InstallFile]) -> StatGate {
    let mut gate = StatGate::default();
    for file in inventory {
        let in_native_tree = file
            .path
            .split_once('/')
            .is_some_and(|(tree, _)| NATIVE_TREES.contains(&tree));
        if !in_native_tree {
            continue;
        }
        match std::fs::metadata(game_dir.join(&file.path)) {
            Ok(metadata) if metadata.is_file() && metadata.len() == file.length => {}
            Ok(_) => gate.mismatched += 1,
            Err(_) => gate.missing += 1,
        }
    }
    gate
}

fn read_game_version(game_dir: &Path) -> Option<String> {
    std::fs::read_to_string(game_dir.join("game.ver"))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::version::FFXIV_GAME_VERSION;
    use std::fs;

    #[test]
    fn no_dir_is_not_found() {
        let status = check_install(None, ClientKind::Retail);
        assert_eq!(status.state, InstallState::NotFound);
        assert_eq!(status.game_dir, None);
    }

    #[test]
    fn missing_dir_is_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let gone = tmp.path().join("nope");
        let status = check_install(Some(&gone), ClientKind::Retail);
        assert_eq!(status.state, InstallState::NotFound);
    }

    #[test]
    fn dir_without_boot_exe_is_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let status = check_install(Some(tmp.path()), ClientKind::Retail);
        assert_eq!(status.state, InstallState::NotFound);
        assert_eq!(status.game_dir.as_deref(), Some(tmp.path()));
    }

    #[test]
    fn base_install_is_outdated_and_reports_its_version() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("ffxivboot.exe"), b"x").unwrap();
        fs::write(tmp.path().join("game.ver"), "2010.07.10.0000\n").unwrap();
        let status = check_install(Some(tmp.path()), ClientKind::Retail);
        assert_eq!(
            status.state,
            InstallState::FoundOutdated {
                game_version: Some("2010.07.10.0000".into())
            }
        );
    }

    #[test]
    fn boot_exe_without_game_ver_is_outdated() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("ffxivboot.exe"), b"x").unwrap();
        let status = check_install(Some(tmp.path()), ClientKind::Retail);
        assert_eq!(
            status.state,
            InstallState::FoundOutdated { game_version: None }
        );
    }

    #[test]
    fn target_game_ver_without_client_exe_is_outdated() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("ffxivboot.exe"), b"x").unwrap();
        fs::write(tmp.path().join("game.ver"), FFXIV_GAME_VERSION).unwrap();
        let status = check_install(Some(tmp.path()), ClientKind::Retail);
        assert!(matches!(status.state, InstallState::FoundOutdated { .. }));
    }

    #[test]
    fn final_install_is_ready() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("ffxivboot.exe"), b"x").unwrap();
        fs::write(tmp.path().join("ffxivgame.exe"), b"x").unwrap();
        fs::write(tmp.path().join("game.ver"), FFXIV_GAME_VERSION).unwrap();
        let status = check_install(Some(tmp.path()), ClientKind::Retail);
        assert_eq!(status.state, InstallState::Ready);
    }

    #[test]
    fn install_receipt_blocks_readiness_even_with_final_version_files() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("ffxivboot.exe"), b"x").unwrap();
        fs::write(tmp.path().join("ffxivgame.exe"), b"x").unwrap();
        fs::write(tmp.path().join("game.ver"), FFXIV_GAME_VERSION).unwrap();
        let receipt = tmp.path().join(crate::content::INSTALL_RECEIPT_FILE);
        fs::write(&receipt, b"pending verification").unwrap();
        assert_eq!(
            check_install(Some(tmp.path()), ClientKind::Retail).state,
            InstallState::NotFound
        );
        assert!(!check_game_version(tmp.path()));
        fs::remove_file(receipt).unwrap();
        assert_eq!(
            check_install(Some(tmp.path()), ClientKind::Retail).state,
            InstallState::Ready
        );
    }

    fn native_state(dir: &Path) -> InstallState {
        check_install(Some(dir), ClientKind::Native).state
    }

    fn native_tree() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("data")).unwrap();
        fs::create_dir(tmp.path().join("client")).unwrap();
        fs::write(tmp.path().join("game.ver"), FFXIV_GAME_VERSION).unwrap();
        tmp
    }

    #[test]
    fn a_native_install_is_ready_without_any_executable() {
        let tmp = native_tree();
        assert_eq!(native_state(tmp.path()), InstallState::Ready);
        assert!(matches!(
            check_install(Some(tmp.path()), ClientKind::Retail).state,
            InstallState::NotFound
        ));
    }

    #[test]
    fn a_native_install_needs_both_trees_and_no_receipt() {
        assert_eq!(
            check_install(None, ClientKind::Native).state,
            InstallState::NotFound
        );
        for tree in NATIVE_TREES {
            let tmp = native_tree();
            fs::remove_dir(tmp.path().join(tree)).unwrap();
            assert_eq!(native_state(tmp.path()), InstallState::NotFound, "{tree}");
            fs::write(tmp.path().join(tree), b"not a directory").unwrap();
            assert_eq!(native_state(tmp.path()), InstallState::NotFound, "{tree}");
        }
        let tmp = native_tree();
        fs::write(
            tmp.path().join(crate::content::INSTALL_RECEIPT_FILE),
            b"pending verification",
        )
        .unwrap();
        assert_eq!(native_state(tmp.path()), InstallState::NotFound);
    }

    #[test]
    fn a_native_install_without_the_final_version_is_outdated() {
        let tmp = native_tree();
        fs::write(tmp.path().join("game.ver"), "2010.07.10.0000\n").unwrap();
        assert_eq!(
            native_state(tmp.path()),
            InstallState::FoundOutdated {
                game_version: Some("2010.07.10.0000".into())
            }
        );
        fs::remove_file(tmp.path().join("game.ver")).unwrap();
        assert_eq!(
            native_state(tmp.path()),
            InstallState::FoundOutdated { game_version: None }
        );
    }

    fn entry(path: &str, length: u64) -> InstallFile {
        InstallFile {
            path: path.into(),
            length,
            sha256: "0".repeat(64),
        }
    }

    #[test]
    fn stat_gate_counts_missing_and_mismatched_native_entries_only() {
        let tmp = native_tree();
        fs::write(tmp.path().join("data/good.DAT"), b"abcd").unwrap();
        fs::write(tmp.path().join("client/short.bin"), b"ab").unwrap();
        fs::create_dir(tmp.path().join("client/folder.bin")).unwrap();
        // The digest is wrong on every entry, so passing proves no content is hashed.
        let inventory = [
            entry("data/good.DAT", 4),
            entry("data/absent.DAT", 4),
            entry("client/short.bin", 4),
            entry("client/folder.bin", 4),
            entry("ffxivgame.exe", 99),
            entry("ffxivboot.exe", 99),
            entry("database/outside.bin", 1),
        ];
        let gate = stat_gate(tmp.path(), &inventory);
        assert_eq!(
            gate,
            StatGate {
                missing: 1,
                mismatched: 2
            }
        );
        assert!(!gate.passed());
        assert!(stat_gate(tmp.path(), &inventory[..1]).passed());
        assert!(!tmp.path().join("ffxivgame.exe").exists());
    }

    #[test]
    fn the_shipped_inventory_names_entries_under_both_native_trees() {
        let base = crate::content::manifest::shipped_manifest()
            .unwrap()
            .base
            .unwrap();
        let empty = tempfile::tempdir().unwrap();
        let expected = base
            .final_files
            .iter()
            .filter(|file| file.path.starts_with("data/") || file.path.starts_with("client/"))
            .count();
        assert!(expected > 0);
        assert_eq!(
            stat_gate(empty.path(), &base.final_files),
            StatGate {
                missing: expected,
                mismatched: 0
            }
        );
    }
}
