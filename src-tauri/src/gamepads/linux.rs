use std::collections::BTreeMap;
use std::sync::Weak;
use std::time::{Duration, Instant};

use super::{GamepadSnapshot, PadDeviceId, SnapshotState};

const POLL_INTERVAL: Duration = Duration::from_millis(16);
const SCAN_INTERVAL: Duration = Duration::from_secs(1);
const NAVIGATION_THRESHOLD: f32 = 0.55;

pub(super) fn poll(output: &Weak<SnapshotState>) -> Result<(), String> {
    for (name, value) in [
        ("SDL_GAMECONTROLLER_ALLOW_STEAM_VIRTUAL_GAMEPAD", "1"),
        ("SDL_JOYSTICK_HIDAPI_STEAM", "1"),
        // SDL owns no window here. JS gates navigation on the Tauri window's focus.
        ("SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", "1"),
    ] {
        if std::env::var_os(name).is_none() {
            sdl2::hint::set(name, value);
        }
    }
    let sdl = sdl2::init()?;
    let subsystem = sdl.game_controller()?;
    let mut events = sdl.event_pump()?;
    let mut controllers = BTreeMap::new();
    let mut next_scan = Instant::now();
    tracing::info!("Launcher controller backend = native SDL");
    while let Some(output) = output.upgrade() {
        let mut rescan = false;
        for event in events.poll_iter() {
            if matches!(
                event,
                sdl2::event::Event::ControllerDeviceAdded { .. }
                    | sdl2::event::Event::ControllerDeviceRemoved { .. }
            ) {
                rescan = true;
            }
        }
        controllers.retain(|_, pad: &mut sdl2::controller::GameController| pad.attached());
        if rescan || Instant::now() >= next_scan {
            for index in 0..subsystem.num_joysticks()? {
                if !subsystem.is_game_controller(index) {
                    continue;
                }
                match subsystem.open(index) {
                    Ok(pad) => {
                        let id = pad.instance_id();
                        controllers.entry(id).or_insert_with(|| {
                            tracing::info!(controller = %pad.name(), "Launcher SDL controller connected");
                            pad
                        });
                    }
                    Err(error) => tracing::warn!(%error, "Launcher SDL could not open controller"),
                }
            }
            next_scan = Instant::now() + SCAN_INTERVAL;
        }
        let mut snapshots: Vec<_> = controllers
            .iter()
            .map(|(&index, pad)| sample_controller(index, pad))
            .collect();
        let mut ordinals = BTreeMap::new();
        for pad in &mut snapshots {
            if let Some(device) = &mut pad.device {
                let index = ordinals.entry((device.vendor, device.product)).or_insert(0);
                device.index = *index;
                *index += 1;
            }
        }
        let mut state = output.lock().map_err(|e| e.to_string())?;
        let previous = state.as_ref().map(Vec::as_slice).unwrap_or_default();
        assign_active_controller(&mut snapshots, previous);
        *state = Ok(snapshots);
        drop(state);
        drop(output);
        std::thread::sleep(POLL_INTERVAL);
    }
    Ok(())
}

fn assign_active_controller(pads: &mut [GamepadSnapshot], previous: &[GamepadSnapshot]) {
    let current = previous
        .iter()
        .find(|pad| pad.active)
        .and_then(|active| pads.iter().find(|pad| pad.index == active.index))
        .or_else(|| pads.first());
    let newly_active = |pad: &&GamepadSnapshot| {
        let old = previous.iter().find(|old| old.index == pad.index);
        pad.buttons
            .iter()
            .enumerate()
            .any(|(index, &pressed)| pressed && old.is_none_or(|old| !old.buttons[index]))
            || pad.axes.iter().enumerate().any(|(index, &axis)| {
                // Match the launcher's navigation threshold and ignore stick drift.
                axis.abs() >= NAVIGATION_THRESHOLD
                    && old.is_none_or(|old| {
                        old.axes[index].abs() < NAVIGATION_THRESHOLD
                            || old.axes[index].signum() != axis.signum()
                    })
            })
    };
    // Keep mirrored physical/virtual inputs stable when both activate together.
    let active = current
        .filter(newly_active)
        .or_else(|| pads.iter().find(newly_active))
        .or(current)
        .map(|pad| pad.index);
    for pad in pads {
        pad.active = Some(pad.index) == active;
    }
}

fn sample_controller(index: u32, pad: &sdl2::controller::GameController) -> GamepadSnapshot {
    use sdl2::controller::{Axis, Button};
    // Match the Web Gamepad standard layout consumed by readControllerActions.
    let mut buttons = [false; 17];
    for (slot, button) in [
        (0, Button::A),
        (1, Button::B),
        (2, Button::X),
        (3, Button::Y),
        (4, Button::LeftShoulder),
        (5, Button::RightShoulder),
        (8, Button::Back),
        (9, Button::Start),
        (10, Button::LeftStick),
        (11, Button::RightStick),
        (12, Button::DPadUp),
        (13, Button::DPadDown),
        (14, Button::DPadLeft),
        (15, Button::DPadRight),
        (16, Button::Guide),
    ] {
        buttons[slot] = pad.button(button);
    }
    buttons[6] = pad.axis(Axis::TriggerLeft) > 16383;
    buttons[7] = pad.axis(Axis::TriggerRight) > 16383;
    GamepadSnapshot {
        index,
        id: pad.name(),
        axes: [
            normalize_axis(pad.axis(Axis::LeftX)),
            normalize_axis(pad.axis(Axis::LeftY)),
            normalize_axis(pad.axis(Axis::RightX)),
            normalize_axis(pad.axis(Axis::RightY)),
        ],
        buttons,
        active: false,
        device: pad
            .vendor_id()
            .zip(pad.product_id())
            .map(|(vendor, product)| PadDeviceId {
                vendor,
                product,
                index: 0,
            }),
    }
}

fn normalize_axis(value: i16) -> f32 {
    if value < 0 {
        value as f32 / 32768.0
    } else {
        value as f32 / 32767.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdl2::sys;
    use std::sync::{Arc, Mutex};

    use super::super::LauncherGamepads;

    fn snapshot(index: u32, vendor: u16, product: u16, active: bool) -> GamepadSnapshot {
        GamepadSnapshot {
            index,
            id: "Test controller".into(),
            axes: [0.0; 4],
            buttons: [false; 17],
            active,
            device: Some(PadDeviceId {
                vendor,
                product,
                index: 0,
            }),
        }
    }

    #[test]
    fn input_handoff_follows_switch_then_other_pads_while_steam_stays_connected() {
        let steam = snapshot(7, 0x28DE, 0x11FF, true);
        let switch = snapshot(11, 0x20D6, 0xA713, false);
        let previous = vec![steam.clone(), switch.clone()];
        let mut pads = previous.clone();
        pads[1].buttons[0] = true;
        assign_active_controller(&mut pads, &previous);
        assert!(!pads[0].active);
        assert!(pads[1].active);
        let state = LauncherGamepads {
            snapshot: Arc::new(Mutex::new(Ok(pads.clone()))),
        };
        assert_eq!(state.preferred_controller(), switch.device);

        // A held button must not reclaim ownership from a newly used controller.
        let previous = pads.clone();
        pads[0].buttons[0] = true;
        assign_active_controller(&mut pads, &previous);
        assert!(pads[0].active);
        assert!(!pads[1].active);

        // Stick drift must not steal focus; meaningful new movement can.
        let previous = pads.clone();
        pads[1].axes[0] = 0.12;
        assign_active_controller(&mut pads, &previous);
        assert!(pads[0].active);
        let previous = pads.clone();
        pads[1].axes[0] = 0.8;
        assign_active_controller(&mut pads, &previous);
        assert!(pads[1].active);

        // If the chosen pad disconnects, the remaining controller becomes active.
        let previous = pads.clone();
        pads.remove(1);
        assign_active_controller(&mut pads, &previous);
        assert!(pads[0].active);
    }

    #[test]
    fn virtual_sdl_controller_maps_buttons_sticks_triggers_and_disconnect() {
        // No OS virtual device or physical controller is created or modified.
        let sdl = sdl2::init().unwrap();
        let controllers = sdl.game_controller().unwrap();
        let joysticks = sdl.joystick().unwrap();
        let mut events = sdl.event_pump().unwrap();
        let index = unsafe {
            sys::SDL_JoystickAttachVirtual(
                sys::SDL_JoystickType::SDL_JOYSTICK_TYPE_GAMECONTROLLER,
                6,
                16,
                0,
            )
        };
        assert!(index >= 0, "{}", sdl2::get_error());
        let joystick = joysticks.open(index as u32).unwrap();
        let mapping = format!(
            "{},Launcher Test,a:b0,b:b1,x:b2,y:b3,back:b4,guide:b5,start:b6,leftstick:b7,rightstick:b8,leftshoulder:b9,rightshoulder:b10,dpup:b11,dpdown:b12,dpleft:b13,dpright:b14,leftx:a0,lefty:a1,rightx:a2,righty:a3,lefttrigger:a4,righttrigger:a5,",
            joystick.guid()
        );
        controllers.add_mapping(&mapping).unwrap();
        let pad = controllers.open(index as u32).unwrap();
        let raw = unsafe { sys::SDL_JoystickFromInstanceID(joystick.instance_id() as i32) };
        assert!(!raw.is_null());
        unsafe {
            assert_eq!(sys::SDL_JoystickSetVirtualButton(raw, 0, 1), 0);
            assert_eq!(sys::SDL_JoystickSetVirtualButton(raw, 11, 1), 0);
            assert_eq!(sys::SDL_JoystickSetVirtualAxis(raw, 0, i16::MIN), 0);
            assert_eq!(sys::SDL_JoystickSetVirtualAxis(raw, 5, i16::MAX), 0);
        }
        events.pump_events();
        let state = sample_controller(pad.instance_id(), &pad);
        assert!(state.buttons[0], "A must map to confirm");
        assert!(state.buttons[12], "D-pad up must map to up");
        assert!(
            state.buttons[7],
            "Right trigger must use standard button slot 7"
        );
        assert_eq!(state.axes[0], -1.0);
        assert!(!state.buttons[1]);
        unsafe {
            sys::SDL_JoystickSetVirtualButton(raw, 0, 0);
            sys::SDL_JoystickSetVirtualButton(raw, 11, 0);
        }
        events.pump_events();
        assert!(!sample_controller(pad.instance_id(), &pad).buttons[0]);
        assert_eq!(unsafe { sys::SDL_JoystickDetachVirtual(index) }, 0);
        events.pump_events();
        assert!(!pad.attached());
    }
}
