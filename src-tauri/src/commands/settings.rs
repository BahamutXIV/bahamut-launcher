use bahamut_launcher::config::controller_config::ControllerConfig;
use bahamut_launcher::config::preferences::{ClientKind, valid_borderless_monitor_id};
use bahamut_launcher::platform;
use bahamut_launcher::profiles::ServerProfile;

use crate::presentation::{
    BorderlessMonitorView, GameSettingsPayload, GameSettingsView, LauncherBehaviorView,
    PadSetupView, ServerSettingsView, borderless_monitor_view, game_settings_view,
    replace_game_settings,
};
use crate::shell_config::{
    load_launcher_config, resolve_client_kind, resolve_game_dir, update_launcher_config,
};

const PAD_SETUP_SUPPORTED: bool = cfg!(target_os = "linux");

#[tauri::command]
pub(crate) fn launch_config_tool() -> Result<(), String> {
    if resolve_client_kind() != ClientKind::Retail {
        return Err("XIV Config applies to the retail client only.".into());
    }
    let game_dir =
        resolve_game_dir().ok_or_else(|| "No valid game install selected.".to_owned())?;
    platform::launch_config_tool(&game_dir)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) fn config_tool_supported() -> bool {
    config_tool_available(cfg!(target_os = "windows"), resolve_client_kind())
}

fn config_tool_available(windows: bool, client_kind: ClientKind) -> bool {
    windows && client_kind == ClientKind::Retail
}

#[tauri::command]
pub(crate) fn get_client_kind() -> Result<ClientKind, String> {
    Ok(load_launcher_config()?.preferences.launcher.client_kind)
}

#[tauri::command]
pub(crate) fn set_client_kind(client_kind: ClientKind) -> Result<ClientKind, String> {
    let config = update_launcher_config(|config| {
        config.preferences.launcher.client_kind = client_kind;
        Ok(())
    })?;
    Ok(config.preferences.launcher.client_kind)
}

#[tauri::command]
pub(crate) fn get_game_settings() -> Result<GameSettingsView, String> {
    Ok(game_settings_view(load_launcher_config()?.preferences.game))
}

#[tauri::command]
pub(crate) fn set_game_settings(settings: GameSettingsPayload) -> Result<GameSettingsView, String> {
    let config = update_launcher_config(|config| replace_game_settings(config, settings))?;
    Ok(game_settings_view(config.preferences.game))
}

#[tauri::command]
pub(crate) fn get_launcher_behavior() -> Result<LauncherBehaviorView, String> {
    let config = load_launcher_config()?;
    Ok(LauncherBehaviorView {
        close_on_game_start: config.preferences.launcher.close_on_game_start,
        native_resolution_override: config.preferences.launcher.native_resolution_override,
        frame_rate: config.preferences.launcher.frame_rate,
    })
}

#[tauri::command]
pub(crate) fn set_close_on_game_start(
    close_on_game_start: bool,
) -> Result<LauncherBehaviorView, String> {
    let config = update_launcher_config(|config| {
        config.preferences.launcher.close_on_game_start = close_on_game_start;
        Ok(())
    })?;
    Ok(LauncherBehaviorView {
        close_on_game_start: config.preferences.launcher.close_on_game_start,
        native_resolution_override: config.preferences.launcher.native_resolution_override,
        frame_rate: config.preferences.launcher.frame_rate,
    })
}

#[tauri::command]
pub(crate) fn set_native_resolution_override(
    native_resolution_override: bool,
) -> Result<LauncherBehaviorView, String> {
    let config = update_launcher_config(|config| {
        config.preferences.launcher.native_resolution_override = native_resolution_override;
        Ok(())
    })?;
    Ok(LauncherBehaviorView {
        close_on_game_start: config.preferences.launcher.close_on_game_start,
        native_resolution_override: config.preferences.launcher.native_resolution_override,
        frame_rate: config.preferences.launcher.frame_rate,
    })
}

#[tauri::command]
pub(crate) fn set_frame_rate(frame_rate: u8) -> Result<LauncherBehaviorView, String> {
    let config = update_launcher_config(|config| {
        config.preferences.launcher.frame_rate = frame_rate;
        Ok(())
    })?;
    Ok(LauncherBehaviorView {
        close_on_game_start: config.preferences.launcher.close_on_game_start,
        native_resolution_override: config.preferences.launcher.native_resolution_override,
        frame_rate: config.preferences.launcher.frame_rate,
    })
}

#[tauri::command]
pub(crate) fn get_pad_setup() -> Result<PadSetupView, String> {
    let config = ControllerConfig::load().map_err(|error| error.to_string())?;
    Ok(PadSetupView {
        supported: PAD_SETUP_SUPPORTED,
        enabled: config.pad_setup,
    })
}

#[tauri::command]
pub(crate) fn set_pad_setup(enabled: bool) -> Result<PadSetupView, String> {
    if !PAD_SETUP_SUPPORTED {
        return Err("Gamepad setup is available only on Linux.".into());
    }
    let config = ControllerConfig { pad_setup: enabled };
    config.save().map_err(|error| error.to_string())?;
    Ok(PadSetupView {
        supported: PAD_SETUP_SUPPORTED,
        enabled: config.pad_setup,
    })
}

#[tauri::command]
pub(crate) fn get_borderless_monitors() -> Result<BorderlessMonitorView, String> {
    let snapshot = platform::enumerate_borderless_monitors()?;
    let config = load_launcher_config()?;
    Ok(borderless_monitor_view(
        snapshot,
        config.preferences.launcher.borderless_monitor,
    ))
}

#[tauri::command]
pub(crate) fn set_borderless_monitor(
    monitor_id: Option<String>,
) -> Result<BorderlessMonitorView, String> {
    if let Some(id) = &monitor_id
        && !valid_borderless_monitor_id(id)
    {
        return Err(
            "Monitor identity must be nonempty, at most 1024 UTF-8 bytes, and contain no control characters."
                .into(),
        );
    }
    let snapshot = platform::enumerate_borderless_monitors()?;
    let config = update_launcher_config(|config| {
        config.preferences.launcher.borderless_monitor = monitor_id.clone();
        Ok(())
    })?;
    Ok(borderless_monitor_view(
        snapshot,
        config.preferences.launcher.borderless_monitor,
    ))
}

#[tauri::command]
pub(crate) fn get_server_settings() -> Result<ServerSettingsView, String> {
    let config = load_launcher_config()?;
    Ok(ServerSettingsView {
        selected_server: config.selected_server,
        servers: config.servers,
    })
}

#[tauri::command]
pub(crate) fn set_selected_server(display_name: String) -> Result<ServerSettingsView, String> {
    let config = update_launcher_config(|config| {
        config
            .select_server(&display_name)
            .map_err(|error| error.to_string())
    })?;
    Ok(ServerSettingsView {
        selected_server: config.selected_server,
        servers: config.servers,
    })
}

#[tauri::command]
pub(crate) fn save_server_profile(
    original_display_name: String,
    profile: ServerProfile,
) -> Result<ServerSettingsView, String> {
    let config = update_launcher_config(|config| {
        config
            .replace_server(&original_display_name, profile)
            .map_err(|error| error.to_string())
    })?;
    Ok(ServerSettingsView {
        selected_server: config.selected_server,
        servers: config.servers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xiv_config_is_offered_for_the_retail_client_on_windows_only() {
        assert!(config_tool_available(true, ClientKind::Retail));
        assert!(!config_tool_available(true, ClientKind::Native));
        assert!(!config_tool_available(false, ClientKind::Retail));
    }
}
