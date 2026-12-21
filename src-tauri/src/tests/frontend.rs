use super::frontend_source;

#[test]
fn frontend_gamepad_poll_reads_only_the_active_controller() {
    let frontend = frontend_source();
    assert!(frontend.contains(
        "readControllerActions(activeGamepad, controllerStates.get(activeGamepad.index))"
    ));
    assert!(!frontend.contains("for (const gamepad of gamepads.filter(Boolean))"));
}

#[test]
fn settings_frontend_matches_flat_backend_contract() {
    let frontend = frontend_source();
    assert!(frontend.contains("invoke('get_game_settings')"));
    assert!(frontend.contains("invoke('set_game_settings', { settings:next })"));
    assert!(frontend.contains("invoke('get_launcher_behavior')"));
    assert!(frontend.contains("invoke('set_close_on_game_start', { closeOnGameStart })"));
    assert!(frontend.contains("invoke('get_client_kind')"));
    assert!(frontend.contains("invoke('set_client_kind', { clientKind:next })"));
    assert!(frontend.contains("data-client-kind-choice=\"retail\""));
    assert!(frontend.contains("data-client-kind-choice=\"native\""));
    assert!(frontend.contains(">Game Client<"));
    assert!(
        frontend.contains("invoke('set_native_resolution_override', { nativeResolutionOverride })")
    );
    assert!(frontend.contains("invoke(action === 'create' ? 'create_backup' : 'restore_backup'"));
    assert!(frontend.contains("User Settings and Macros"));
    assert!(frontend.contains("data-backup-target=\"extensions\""));
    assert!(frontend.contains("Open Backup Folder"));
    assert!(frontend.contains("Open Install Folder"));
    assert!(frontend.contains("id=\"settings-confirmation-dialog\""));
    assert!(frontend.contains("data-settings-tab=\"general\""));
    assert!(frontend.contains("data-settings-tab=\"graphics\""));
    assert!(frontend.contains("data-settings-tab=\"misc\""));
    assert!(!frontend.contains("maintenance"));
    assert!(!frontend.contains("data-settings-tab=\"controls\""));
    assert!(!frontend.contains("id=\"screenshot-hotkey\""));
    assert!(frontend.contains("Close Launcher on Game Start"));
    assert!(frontend.contains("Native Resolution Override"));
    assert!(!frontend.contains(">Language<"));
    assert!(frontend.contains("data-action=\"open-profiles\""));
    assert!(frontend.contains("data-screen=\"profiles\""));
    assert!(frontend.contains("data-help-action=\"open\""));
    assert!(frontend.contains("Incorrect username or password."));
    assert!(!frontend.contains("The username or password was not accepted."));
    assert!(!frontend.contains("Game settings saved."));
    assert!(!frontend.contains("data-game-settings-tab"));
    assert!(frontend.contains("data-settings-action=\"open-config\""));
    assert!(frontend.contains("config_tool_supported"));
    assert!(frontend.contains("launch_config_tool"));
    assert!(!frontend.contains("data-extension-folder=\"logs\""));
    assert!(!frontend.contains("get_extension_runtime_status"));
    assert!(!frontend.contains("run_extension_diagnostics"));
    assert!(!frontend.contains("Overlay packages"));
    assert!(!frontend.contains("Enabled packages are applied in first-hit order."));
    assert!(!frontend.contains("Open Overlay Folder"));
    assert!(!frontend.contains("data-extension-folder=\"dats\""));
    assert!(!frontend.contains("Overlay scale"));
    assert!(!frontend.contains("Update channel"));
    assert!(!frontend.contains("data-extension-action"));
    assert!(!frontend.contains("value=\"Ctrl+Shift+O\""));
    assert!(!frontend.contains("Use the packaged runtime on the next game launch"));
    assert!(!frontend.contains("Extensions were quarantined"));
    assert!(!frontend.contains("Steam Deck support is unavailable."));
    assert!(frontend.contains("Steam Deck not detected."));
    assert!(frontend.contains("Apply Steam Deck Defaults"));
    assert!(!frontend.contains("The current controller remains active while connected"));
    assert!(!frontend.contains("first connected controller with recent input"));
    assert!(!frontend.contains("id=\"shell-status\""));
    assert!(!frontend.contains(" title=\""));
}

#[test]
fn frontend_handles_the_native_launch_outcomes() {
    let frontend = frontend_source();
    assert!(frontend.contains("invoke('take_native_exit')"));
    assert!(frontend.contains("if (code !== 5) return;\n  forgetSession();"));
    assert!(frontend.contains("error?.kind === 'session-expired') {\n      forgetSession();"));
    assert!(frontend.contains("'repair-required':"));
    assert!(frontend.contains("'native-client-missing':"));
    assert!(frontend.contains("Repair Install in Settings"));
}

/// The browser test runs only in hosted CI, so its row expectations for Settings > General are
/// compared with the markup here.
#[test]
fn browser_test_expects_the_general_settings_rows() {
    let html = include_str!("../../ui/index.html").replace("\r\n", "\n");
    let browser = include_str!("../../ui/browser-test.mjs").replace("\r\n", "\n");
    let pane = html
        .split_once("data-settings-pane=\"general\"")
        .and_then(|(_, rest)| rest.split_once("data-settings-pane=\"graphics\""))
        .map(|(pane, _)| pane)
        .unwrap();
    let cards: Vec<Vec<&str>> = pane
        .split("<article ")
        .skip(1)
        .map(|card| {
            card.split("class=\"settings-label\"")
                .skip(1)
                .map(|label| {
                    let text = label.split_once('>').unwrap().1;
                    text.split_once('<').unwrap().0
                })
                .collect()
        })
        .collect();
    let labels: Vec<String> = cards.iter().map(|card| card.join(",")).collect();
    let expected = format!("generalLabels.join('|') !== '{}'", labels.join("|"));
    assert!(browser.contains(&expected), "{expected}");

    assert!(cards[0].contains(&"Game Client"));
    assert!(browser.contains("[data-client-kind-choice],[data-object-distance-selection]"));
    assert!(browser.contains(",Game Client:launcher.client_kind,"));
    // The rows of the first card that no game setting owns stay enabled without config.sys.
    let first_card = pane.split("<article ").nth(1).unwrap();
    let launcher_rows = first_card
        .split("data-gamepad-settings-row")
        .skip(1)
        .filter(|row| !row.contains("data-game-setting-choice"))
        .count();
    assert!(browser.contains(&format!("availableGeneralRows.length !== {launcher_rows} ")));
    // D-pad down visits the rows in markup order.
    let position = |label: &str| cards[0].iter().position(|row| *row == label).unwrap();
    assert_eq!(
        position("Game Client"),
        position("Close Launcher on Game Start") + 1
    );
    assert!(browser.contains("document.activeElement !== clientKindRow"));
}
