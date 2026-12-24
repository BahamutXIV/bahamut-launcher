//! Private managed engine containing the Wine 11.18 controller hot-plug fix.
//!
//! Wine loads builtins from its engine before WINEDLLPATH; keep the verified
//! upstream tree intact and replace the driver in a separate tree.

use std::fs::{self, OpenOptions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

const DRIVER_VERSION: &str = "11.18";
const LOCK_FILE: &str = ".controller-wine.lock";
const STAGING_PREFIX: &str = ".controller-wine-stage-";
const DRIVER_PATH: &str = "lib/wine/x86_64-windows/winebus.sys";
const UNIX_DRIVER_PATH: &str = "lib/wine/x86_64-unix/winebus.so";
const MARKER: &str = ".bahamut-controller-driver";
const DRIVER: &[u8] = include_bytes!("../../../third_party/wine-controller/winebus.sys");

pub(super) fn ensure_engine(cache_root: &Path, original: &Path) -> Result<PathBuf, String> {
    if super::ENGINE_VERSION != DRIVER_VERSION {
        return Err(
            "the controller driver must be rebuilt for the selected Wine engine version".into(),
        );
    }
    install(cache_root, original, DRIVER)
        .map_err(|error| format!("installing the managed Wine controller hot-plug fix: {error}"))
}

fn install(cache_root: &Path, original: &Path, driver: &[u8]) -> std::io::Result<PathBuf> {
    let upstream = fs::read_to_string(original.join(super::CACHE_VERIFICATION_MARKER))?;
    let driver_hash = format!("{:x}", Sha256::digest(driver));
    let identity = format!("{upstream}\n{driver_hash}\n");
    let destination = cache_root.join(format!(
        ".controller-wine-{}-{upstream}-{driver_hash}",
        super::ENGINE_VERSION
    ));
    if verified(&destination, &identity, driver) {
        return Ok(destination);
    }

    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(cache_root.join(LOCK_FILE))?;
    lock.lock()?;
    if verified(&destination, &identity, driver) {
        return Ok(destination);
    }

    let staging = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(cache_root)?;
    let engine = staging.path().join("engine");
    clone_tree(original, &engine)?;
    // Never truncate a hard-linked file: create a separate inode and rename it.
    let replacement = staging.path().join("winebus.sys");
    fs::write(&replacement, driver)?;
    fs::set_permissions(&replacement, fs::Permissions::from_mode(0o644))?;
    fs::rename(&replacement, engine.join(DRIVER_PATH))?;
    fs::write(engine.join(MARKER), &identity)?;
    if !verified(&engine, &identity, driver) {
        return Err(std::io::Error::other("incomplete controller Wine engine"));
    }
    super::remove_path(&destination)?;
    fs::rename(engine, &destination)?;
    tracing::info!(engine = %destination.display(), "installed Wine controller hot-plug fix");
    Ok(destination)
}

fn verified(engine: &Path, identity: &str, driver: &[u8]) -> bool {
    !engine.is_symlink()
        && fs::read_to_string(engine.join(MARKER)).is_ok_and(|value| value == identity)
        && super::ENGINE_EXECUTABLES
            .iter()
            .all(|relative| super::is_executable_file(&engine.join(relative)))
        && engine.join(UNIX_DRIVER_PATH).is_file()
        && fs::read(engine.join(DRIVER_PATH)).is_ok_and(|value| value == driver)
}

fn clone_tree(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::create_dir(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let to = destination.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            symlink(fs::read_link(&from)?, to)?;
        } else if kind.is_dir() {
            clone_tree(&from, &to)?;
        } else if kind.is_file() && fs::hard_link(&from, &to).is_err() {
            fs::copy(from, to)?;
        }
    }
    fs::set_permissions(destination, fs::metadata(source)?.permissions())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn embedded_driver_has_the_complete_wine_builtin_signature() {
        // Wine compares all 32 bytes, including padding. A short signature can
        // silently exclude the driver when a fresh prefix installs services.
        let mut signature = [0; 32];
        signature[..16].copy_from_slice(b"Wine builtin DLL");
        assert_eq!(&DRIVER[64..96], &signature);
        let pe = u32::from_le_bytes(DRIVER[60..64].try_into().unwrap()) as usize;
        assert_eq!(&DRIVER[pe..pe + 6], b"PE\0\0\x64\x86");
        // PE32+ resource directory: fresh prefixes need the embedded Wine INF.
        assert_ne!(&DRIVER[pe + 0x98..pe + 0x9c], &[0; 4]);
    }

    #[test]
    #[ignore = "installs into an explicitly selected existing managed Wine cache"]
    fn install_existing_managed_cache() {
        let root = PathBuf::from(
            std::env::var_os("BAHAMUT_TEST_WINE_CACHE").expect("set BAHAMUT_TEST_WINE_CACHE"),
        );
        let pin = crate::platform::runtime_archive::LINUX_WINE_11_18_WOW64;
        let original = root.join(format!(
            "wine-{}-{}",
            super::super::ENGINE_VERSION,
            pin.sha256
        ));
        assert!(
            super::super::engine_is_verified(&original, pin),
            "the pinned upstream engine must already be installed"
        );
        let engine = super::super::ensure_engine(&root).unwrap();
        assert_eq!(fs::read(engine.join(DRIVER_PATH)).unwrap(), DRIVER);
        let version = std::process::Command::new(engine.join("bin/wine"))
            .arg("--version")
            .output()
            .unwrap();
        assert!(version.status.success());
        println!("controller Wine engine: {}", engine.display());
    }

    fn original(root: &Path) -> PathBuf {
        let original = root.join("original");
        for name in ["bin", "lib/wine/x86_64-windows", "lib/wine/x86_64-unix"] {
            fs::create_dir_all(original.join(name)).unwrap();
        }
        for name in super::super::ENGINE_EXECUTABLES {
            let path = original.join(name);
            fs::write(&path, "original executable").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::write(original.join(DRIVER_PATH), "original driver").unwrap();
        fs::write(original.join(UNIX_DRIVER_PATH), "matching Unix library").unwrap();
        fs::write(
            original.join(super::super::CACHE_VERIFICATION_MARKER),
            "upstream-id",
        )
        .unwrap();
        symlink("wine", original.join("bin/wine64")).unwrap();
        original
    }

    #[test]
    fn preserves_original_and_repairs_only_the_private_engine() {
        let root = tempfile::tempdir().unwrap();
        let original = original(root.path());
        let engine = install(root.path(), &original, b"fixed driver").unwrap();
        assert_eq!(
            fs::read(original.join(DRIVER_PATH)).unwrap(),
            b"original driver"
        );
        assert_eq!(fs::read(engine.join(DRIVER_PATH)).unwrap(), b"fixed driver");
        assert_ne!(
            fs::metadata(original.join(DRIVER_PATH)).unwrap().ino(),
            fs::metadata(engine.join(DRIVER_PATH)).unwrap().ino()
        );
        assert_eq!(
            fs::metadata(original.join("bin/wine")).unwrap().ino(),
            fs::metadata(engine.join("bin/wine")).unwrap().ino()
        );
        assert_eq!(
            fs::read_link(engine.join("bin/wine64")).unwrap(),
            Path::new("wine")
        );
        assert_eq!(
            install(root.path(), &original, b"fixed driver").unwrap(),
            engine
        );
        fs::write(engine.join(DRIVER_PATH), b"damaged private driver").unwrap();
        assert_eq!(
            install(root.path(), &original, b"fixed driver").unwrap(),
            engine
        );
        assert_eq!(fs::read(engine.join(DRIVER_PATH)).unwrap(), b"fixed driver");
        assert_eq!(
            fs::read(original.join(DRIVER_PATH)).unwrap(),
            b"original driver"
        );
        assert!(!fs::read_dir(root.path()).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(STAGING_PREFIX)
        }));
    }

    #[test]
    fn concurrent_installs_publish_one_complete_engine() {
        let root = tempfile::tempdir().unwrap();
        let original = original(root.path());
        std::thread::scope(|scope| {
            let first = scope.spawn(|| install(root.path(), &original, b"fixed driver").unwrap());
            let second = scope.spawn(|| install(root.path(), &original, b"fixed driver").unwrap());
            assert_eq!(first.join().unwrap(), second.join().unwrap());
        });
        let first = install(root.path(), &original, b"fixed driver").unwrap();
        let updated = install(root.path(), &original, b"updated driver").unwrap();
        assert_ne!(first, updated);
        assert_eq!(fs::read(first.join(DRIVER_PATH)).unwrap(), b"fixed driver");
    }
}
