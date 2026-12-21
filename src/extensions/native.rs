//! The extension block of the native launch ticket. The values use the helper's names and
//! encodings with host paths, and nothing here checks for the loader, the client module, or the
//! retail executable.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::config::extension_config::{
    CAMERA_ZOOM_PLUGIN_ID, DISCORD_RPC_PLUGIN_ID, DatsConfig, ExtensionsConfig,
    OBJECT_DISTANCE_PLUGIN_ID, SCREENSHOT_PLUGIN_ID,
};
use crate::config::preferences::ScreenshotSettings;

use super::helper::{HelperPlanError, path_arg};
use super::launch_plan::{
    ADDON_CATALOG_ENVIRONMENT, ADDON_MANIFESTS_ENVIRONMENT, ADDON_SETTINGS_ENVIRONMENT,
    CAMERA_ZOOM_ENABLED_ENVIRONMENT, CAMERA_ZOOM_LIMIT_ENVIRONMENT, CHAT_LOGS_ENVIRONMENT,
    DISCORD_RPC_APPLICATION_ID_ENVIRONMENT, DISCORD_RPC_ENABLED_ENVIRONMENT, LaunchPlanError,
    OBJECT_DISTANCE_ENABLED_ENVIRONMENT, OBJECT_DISTANCE_PERCENT_ENVIRONMENT,
    SCREENSHOT_ENABLED_ENVIRONMENT, SCREENSHOT_FORMAT_ENVIRONMENT,
    SCREENSHOT_HIDE_OVERLAYS_ENVIRONMENT, SCREENSHOT_HOTKEY_ENVIRONMENT, SCREENSHOTS_ENVIRONMENT,
    STARTUP_SCRIPT_ENVIRONMENT, encode_path_list, host_path,
};
use super::{
    AddonDiscoveryError, ExtensionLayout, OverlayDiscoveryError, discover_addons_layered,
    discover_overlay_packages_layered, select_addon_manifests, select_overlay_packages,
};

/// Every name the ticket's `extensions` object carries. The native client refuses any other.
/// The DAT package roots travel as the ticket's `overlay_roots` instead.
pub const NATIVE_EXTENSION_NAMES: [&str; 16] = [
    ADDON_MANIFESTS_ENVIRONMENT,
    ADDON_CATALOG_ENVIRONMENT,
    ADDON_SETTINGS_ENVIRONMENT,
    CHAT_LOGS_ENVIRONMENT,
    STARTUP_SCRIPT_ENVIRONMENT,
    SCREENSHOTS_ENVIRONMENT,
    SCREENSHOT_FORMAT_ENVIRONMENT,
    SCREENSHOT_HIDE_OVERLAYS_ENVIRONMENT,
    SCREENSHOT_HOTKEY_ENVIRONMENT,
    SCREENSHOT_ENABLED_ENVIRONMENT,
    DISCORD_RPC_APPLICATION_ID_ENVIRONMENT,
    DISCORD_RPC_ENABLED_ENVIRONMENT,
    OBJECT_DISTANCE_ENABLED_ENVIRONMENT,
    OBJECT_DISTANCE_PERCENT_ENVIRONMENT,
    CAMERA_ZOOM_ENABLED_ENVIRONMENT,
    CAMERA_ZOOM_LIMIT_ENVIRONMENT,
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NativeExtensions {
    pub values: BTreeMap<&'static str, String>,
    /// Enabled DAT package roots in selector order.
    pub dat_roots: Vec<PathBuf>,
}

#[derive(Debug, thiserror::Error)]
pub enum NativeExtensionError {
    #[error(transparent)]
    Addons(#[from] AddonDiscoveryError),
    #[error(transparent)]
    Overlays(#[from] OverlayDiscoveryError),
    #[error(transparent)]
    Plan(#[from] LaunchPlanError),
    #[error(transparent)]
    Path(#[from] HelperPlanError),
    #[error("extension path is not valid UTF-8: {field}")]
    NotUtf8 { field: &'static str },
}

/// Discover and select the installed packages and encode the ticket values for `layout`.
pub fn native_extension_values(
    layout: &ExtensionLayout,
    extensions: &ExtensionsConfig,
    dats: &DatsConfig,
    screenshot: &ScreenshotSettings,
    discord_application_id: &str,
) -> Result<NativeExtensions, NativeExtensionError> {
    let addons = discover_addons_layered(&layout.shipped_addons, &layout.addons)?;
    let overlays = discover_overlay_packages_layered(&layout.shipped_dats, &layout.dats)?;
    let dat_roots = select_overlay_packages(&overlays, &dats.packages).roots;
    let manifests = select_addon_manifests(&addons, &extensions.addons);
    let catalog: Vec<PathBuf> = addons
        .iter()
        .map(|package| package.manifest_path.clone())
        .collect();

    let enabled = |id| extensions.plugin_enabled(id).to_string();
    let values = BTreeMap::from([
        (
            ADDON_MANIFESTS_ENVIRONMENT,
            path_list("addon manifest", &manifests)?,
        ),
        (
            ADDON_CATALOG_ENVIRONMENT,
            path_list("addon catalog manifest", &catalog)?,
        ),
        (
            ADDON_SETTINGS_ENVIRONMENT,
            single_path("addon settings", &layout.addon_settings)?,
        ),
        (
            CHAT_LOGS_ENVIRONMENT,
            single_path("chat logs", &layout.chat_logs)?,
        ),
        (
            STARTUP_SCRIPT_ENVIRONMENT,
            single_path("startup script", &layout.startup_script_path())?,
        ),
        (
            SCREENSHOTS_ENVIRONMENT,
            single_path("screenshots", &layout.screenshots)?,
        ),
        (SCREENSHOT_FORMAT_ENVIRONMENT, screenshot.format.to_string()),
        (
            SCREENSHOT_HIDE_OVERLAYS_ENVIRONMENT,
            screenshot.hide_overlays.to_string(),
        ),
        (SCREENSHOT_HOTKEY_ENVIRONMENT, screenshot.hotkey.to_string()),
        (
            SCREENSHOT_ENABLED_ENVIRONMENT,
            enabled(SCREENSHOT_PLUGIN_ID),
        ),
        (
            DISCORD_RPC_APPLICATION_ID_ENVIRONMENT,
            discord_application_id.to_owned(),
        ),
        (
            DISCORD_RPC_ENABLED_ENVIRONMENT,
            enabled(DISCORD_RPC_PLUGIN_ID),
        ),
        (
            OBJECT_DISTANCE_ENABLED_ENVIRONMENT,
            enabled(OBJECT_DISTANCE_PLUGIN_ID),
        ),
        (
            OBJECT_DISTANCE_PERCENT_ENVIRONMENT,
            extensions.object_distance_percent.to_string(),
        ),
        (
            CAMERA_ZOOM_ENABLED_ENVIRONMENT,
            enabled(CAMERA_ZOOM_PLUGIN_ID),
        ),
        (
            CAMERA_ZOOM_LIMIT_ENVIRONMENT,
            extensions.camera_zoom_limit.to_string(),
        ),
    ]);
    // Every root must be encodable for the ticket, with the same rules as the lists above.
    path_list("DAT overlay root", &dat_roots)?;
    Ok(NativeExtensions { values, dat_roots })
}

/// Newline-delimited host paths in load order.
fn path_list(field: &'static str, paths: &[PathBuf]) -> Result<String, NativeExtensionError> {
    encode_path_list(&host_path, field, paths)?
        .into_string()
        .map_err(|_| NativeExtensionError::NotUtf8 { field })
}

fn single_path(field: &'static str, path: &Path) -> Result<String, NativeExtensionError> {
    let path = path_arg(field, path)?;
    let text = path
        .into_os_string()
        .into_string()
        .map_err(|_| NativeExtensionError::NotUtf8 { field })?;
    if text.contains(['\r', '\n']) {
        return Err(HelperPlanError::LineBreak { field }.into());
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::{ADDON_MANIFEST_FILE_NAME, OVERLAY_MANIFEST_FILE_NAME};
    use std::fs;

    fn write_addon(root: &Path, id: &str) {
        let package = root.join(id);
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("main.lua"), "function draw() end\n").unwrap();
        fs::write(
            package.join(ADDON_MANIFEST_FILE_NAME),
            format!(
                "manifest_schema_version = 1\nid = \"{id}\"\nkind = \"addon\"\nname = \"{id}\"\nauthor = \"Tester\"\nversion = \"1.0.0\"\ndescription = \"Test addon.\"\nentry = \"main.lua\"\napi_version = \"0.1\"\nminimum_runtime_version = \"0.1.0\"\nsupported_client_builds = [\"2012.09.19.0001\"]\ncapabilities = []\n"
            ),
        )
        .unwrap();
    }

    fn write_overlay(root: &Path, id: &str) {
        let package = root.join(id);
        fs::create_dir_all(&package).unwrap();
        fs::write(
            package.join(OVERLAY_MANIFEST_FILE_NAME),
            format!(
                "manifest_schema_version = 1\nid = \"{id}\"\nname = \"{id}\"\nauthor = \"Tester\"\nversion = \"1\"\ndescription = \"Valid\"\n"
            ),
        )
        .unwrap();
    }

    fn layout_with_packages(root: &Path) -> ExtensionLayout {
        let layout = ExtensionLayout::new(&root.join("shipped"), &root.join("state"));
        layout.create().unwrap();
        for id in ["fps", "pos", "wiki"] {
            write_addon(&layout.shipped_addons, id);
        }
        for id in ["alpha", "beta", "gamma"] {
            write_overlay(&layout.dats, id);
        }
        layout
    }

    #[test]
    fn values_are_exactly_the_sixteen_names_with_host_paths() {
        let temp = tempfile::tempdir().unwrap();
        let layout = layout_with_packages(temp.path());
        let extensions = ExtensionsConfig::from_ini_str(
            "[plugins]\n\n[plugin.1]\nid = screenshot\nenabled = false\n\n[plugin.2]\nid = camera-zoom\nenabled = true\n\n[addons]\n\n[addon.1]\nid = wiki\nenabled = true\n\n[addon.2]\nid = pos\nenabled = false\n\n[addon.3]\nid = fps\nenabled = true\n\n[graphics]\nobject_distance_percent = 150\ncamera_zoom_limit = 13\n",
        )
        .unwrap();
        let dats = DatsConfig::from_ini_str(
            "[dats]\n\n[dat.1]\nid = gamma\nenabled = true\n\n[dat.2]\nid = beta\nenabled = false\n\n[dat.3]\nid = alpha\nenabled = true\n",
        )
        .unwrap();

        let built = native_extension_values(
            &layout,
            &extensions,
            &dats,
            &ScreenshotSettings::default(),
            "1234",
        )
        .unwrap();

        let names: Vec<&str> = built.values.keys().copied().collect();
        let mut expected = vec![
            "BAHAMUT_RUNTIME_ADDON_CATALOG",
            "BAHAMUT_RUNTIME_ADDON_MANIFESTS",
            "BAHAMUT_RUNTIME_ADDON_SETTINGS",
            "BAHAMUT_RUNTIME_CAMERA_ZOOM_ENABLED",
            "BAHAMUT_RUNTIME_CAMERA_ZOOM_LIMIT",
            "BAHAMUT_RUNTIME_CHAT_LOGS",
            "BAHAMUT_RUNTIME_DISCORD_APPLICATION_ID",
            "BAHAMUT_RUNTIME_DISCORD_ENABLED",
            "BAHAMUT_RUNTIME_OBJECT_DISTANCE_ENABLED",
            "BAHAMUT_RUNTIME_OBJECT_DISTANCE_PERCENT",
            "BAHAMUT_RUNTIME_SCREENSHOTS",
            "BAHAMUT_RUNTIME_SCREENSHOT_ENABLED",
            "BAHAMUT_RUNTIME_SCREENSHOT_FORMAT",
            "BAHAMUT_RUNTIME_SCREENSHOT_HIDE_OVERLAYS",
            "BAHAMUT_RUNTIME_SCREENSHOT_HOTKEY",
            "BAHAMUT_RUNTIME_STARTUP_SCRIPT",
        ];
        expected.sort_unstable();
        assert_eq!(names, expected);
        let mut declared = NATIVE_EXTENSION_NAMES.to_vec();
        declared.sort_unstable();
        assert_eq!(declared, expected);

        let value = |name: &str| built.values[name].as_str();
        let canonical = |path: PathBuf| fs::canonicalize(path).unwrap();
        let manifest = |id: &str| {
            canonical(
                layout
                    .shipped_addons
                    .join(id)
                    .join(ADDON_MANIFEST_FILE_NAME),
            )
            .to_str()
            .unwrap()
            .to_owned()
        };
        assert_eq!(
            value("BAHAMUT_RUNTIME_ADDON_MANIFESTS"),
            format!("{}\n{}", manifest("wiki"), manifest("fps"))
        );
        assert_eq!(
            value("BAHAMUT_RUNTIME_ADDON_CATALOG"),
            format!(
                "{}\n{}\n{}",
                manifest("fps"),
                manifest("pos"),
                manifest("wiki")
            )
        );
        assert_eq!(
            value("BAHAMUT_RUNTIME_STARTUP_SCRIPT"),
            layout.startup_script_path().to_str().unwrap()
        );
        assert_eq!(value("BAHAMUT_RUNTIME_SCREENSHOT_ENABLED"), "false");
        assert_eq!(value("BAHAMUT_RUNTIME_SCREENSHOT_HIDE_OVERLAYS"), "true");
        assert_eq!(value("BAHAMUT_RUNTIME_SCREENSHOT_FORMAT"), "png");
        assert_eq!(value("BAHAMUT_RUNTIME_SCREENSHOT_HOTKEY"), "print_screen");
        assert_eq!(value("BAHAMUT_RUNTIME_DISCORD_APPLICATION_ID"), "1234");
        assert_eq!(value("BAHAMUT_RUNTIME_CAMERA_ZOOM_ENABLED"), "true");
        assert_eq!(value("BAHAMUT_RUNTIME_CAMERA_ZOOM_LIMIT"), "13");
        assert_eq!(value("BAHAMUT_RUNTIME_OBJECT_DISTANCE_ENABLED"), "false");
        assert_eq!(value("BAHAMUT_RUNTIME_OBJECT_DISTANCE_PERCENT"), "150");

        assert_eq!(
            built.dat_roots,
            [
                canonical(layout.dats.join("gamma")),
                canonical(layout.dats.join("alpha"))
            ]
        );
        for root in &built.dat_roots {
            let root = root.to_str().unwrap();
            assert!(built.values.values().all(|value| !value.contains(root)));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_path_with_a_line_break_or_without_utf8_is_refused() {
        use std::os::unix::ffi::OsStrExt;
        for name in [&b"state\nbroken"[..], &b"state\xff"[..]] {
            let layout = ExtensionLayout::new(
                Path::new("/nonexistent/shipped"),
                &Path::new("/nonexistent").join(std::ffi::OsStr::from_bytes(name)),
            );
            let result = native_extension_values(
                &layout,
                &ExtensionsConfig::default(),
                &DatsConfig::default(),
                &ScreenshotSettings::default(),
                "1",
            );
            assert!(
                matches!(
                    result,
                    Err(NativeExtensionError::NotUtf8 { .. }
                        | NativeExtensionError::Path(HelperPlanError::LineBreak { .. }))
                ),
                "{result:?}"
            );
        }
    }
}
