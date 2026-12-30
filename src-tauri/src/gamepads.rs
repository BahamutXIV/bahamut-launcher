//! Native Linux controller input; WebKit's Gamepad API is not the SDL backend.
#[cfg(target_os = "linux")]
mod linux;

use bahamut_launcher::config::retail_pad::PadDeviceId;
use serde::Serialize;
#[cfg(target_os = "linux")]
use std::sync::{Arc, Mutex};

#[cfg(target_os = "linux")]
type SnapshotState = Mutex<Result<Vec<GamepadSnapshot>, String>>;

#[derive(Clone, Debug, Serialize)]
pub(crate) struct GamepadSnapshot {
    index: u32,
    id: String,
    axes: [f32; 4],
    buttons: [bool; 17],
    active: bool,
    #[cfg(target_os = "linux")]
    #[serde(skip)]
    device: Option<PadDeviceId>,
}

pub(crate) struct LauncherGamepads {
    #[cfg(target_os = "linux")]
    snapshot: Arc<SnapshotState>,
}

impl LauncherGamepads {
    pub(crate) fn preferred_controller(&self) -> Option<PadDeviceId> {
        #[cfg(target_os = "linux")]
        {
            let state = self.snapshot.lock().ok()?;
            state.as_ref().ok()?.iter().find(|pad| pad.active)?.device
        }
        #[cfg(not(target_os = "linux"))]
        None
    }

    pub(crate) fn start() -> Self {
        #[cfg(target_os = "linux")]
        {
            let snapshot = Arc::new(Mutex::new(Ok(Vec::new())));
            // The worker releases SDL when the launcher state is dropped.
            let output = Arc::downgrade(&snapshot);
            if let Err(error) = std::thread::Builder::new()
                .name("launcher-sdl-input".into())
                .spawn(move || {
                    if let Err(error) = linux::poll(&output) {
                        tracing::error!(%error, "Launcher SDL controller input failed");
                        if let Some(output) = output.upgrade()
                            && let Ok(mut state) = output.lock()
                        {
                            *state = Err(error);
                        }
                    }
                })
            {
                *snapshot.lock().unwrap() = Err(error.to_string());
            }
            Self { snapshot }
        }
        #[cfg(not(target_os = "linux"))]
        Self {}
    }
}

#[tauri::command]
pub(crate) fn get_launcher_gamepads(
    state: tauri::State<'_, LauncherGamepads>,
) -> Result<Option<Vec<GamepadSnapshot>>, String> {
    #[cfg(target_os = "linux")]
    {
        state
            .snapshot
            .lock()
            .map_err(|e| e.to_string())?
            .clone()
            .map(Some)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = state;
        Ok(None)
    }
}
