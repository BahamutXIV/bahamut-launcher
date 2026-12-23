# Steam controller layouts

[Back to the documentation index](README.md)

On Linux, automatic controller setup is enabled by default. Choose a Steam
Input layout that outputs gamepad buttons and sticks. Launching directly from
Dolphin also works with Steam's gamepad desktop layout; a Steam shortcut is not
required. The native launcher uses SDL; the managed Wine engine also uses SDL
and includes the controller hot-plug fix described below. Play configures
Wine's SDL backend, enumerates controllers
inside the game's prefix, and selects a matching device. See
[Controller settings](configuration.md#controller-settings) for opt-out,
backups, dependencies, and existing-prefix restart behavior.

Steam Controller trackpad, gyro, grip, keyboard and mouse bindings are still
managed by Steam Input. With automatic setup and the packaged client extension,
controllers can connect or switch during the game; press a button or deliberately
move a stick on the controller you want to use. Steam Input needs permission to access the physical device; the launcher cannot supply missing
host device permissions. Avoid restrictive custom SDL device filters unless
intentional, as explicit overrides are respected.

## Duplicate D-pad input

Use gamepad mode when relying on SDL gamepad input. In a directly launched v7
session, the tester found that the Steam Controller's keyboard mode caused each
D-pad tap to move twice. A focused Wine input capture recorded an arrow-key
press and an XInput D-pad press just 2–5 ms apart for the same taps. Switching
the controller to gamepad mode stopped the duplicate input.

This can also happen when a Steam Input layout sends both arrow keys and
gamepad directions. Use a gamepad layout for native controller navigation;
check for overlapping keyboard bindings if menu directions move twice.

## Hot swapping and verification

The managed Linux Wine 11.18 engine includes a controller driver fix. Wine
previously removed the same HID device from its list twice; when a replacement
arrived between those operations, it could disappear from enumeration and never
start sending input. The fix makes repeated removal safe. The launcher installs
it in a separate engine cache and preserves the upstream engine. A
`BAHAMUT_WINE` override or system Wine fallback is used unchanged and does not
receive this fix.

On 2026-12-21, the tester confirmed USB PowerA Switch → Steam Controller in
gamepad mode → wired DualShock 3 → Steam Controller all controlled the running
game in one session. That test used v8's native launcher and game input code
with the corrected Wine driver. It establishes those physical handoffs; other
controller models, gameplay features, and Steam Deck still need verification.

A headless regression uses process-local SDL virtual controllers and the real
Wine PnP/XInput stack. It rapidly removes and replaces devices, then checks
button delivery from all three models. Stock Wine 11.18 and 11.23 lost input
in this sequence; the corrected driver passes. See the
[driver source and build recipe](../third_party/wine-controller/README.md).

The launcher retains v8's controller selection and hot-swap behavior. Later
experimental retail-record and Steam-detection workarounds were removed. The
fix does not require starting the game with a particular controller attached.
The retail game on the test host freezes when it loses focus, so in-game input
checks must run without opening or focusing another window.

## Keyboard and mouse layout

A keyboard/mouse Steam Input layout remains an alternative. Its Type A key
assignments below are unverified against 1.23b: check the game's configuration.

## Set up

1. In Desktop Mode, add the launcher to Steam. See
   [Steam Deck](../packaging/flatpak/README.md#steam-deck) in the package
   README.
2. In Gaming Mode, open the shortcut's page, open its controller layout, and
   edit it. Steam's menu names differ between versions. A keyboard and mouse
   template, if your Steam offers one, is a reasonable starting point; the
   template name is community-reported.
3. Enter the bindings in the [table](#layout).
4. Put the keyboard and mouse bindings in the action set that is active when
   the game starts. See [Action sets](#action-sets).
5. Start the shortcut, sign in, and choose **Play**.

Steam stores a layout per shortcut, and community reports say it is filed
under the shortcut's name, so renaming the shortcut can detach its layout. A
second shortcut needs its own layout. Community reports also say that Desktop
Mode may apply the desktop layout instead of the shortcut's layout, so the
layout is intended for Gaming Mode.

## Layout

Bindings use Steam's names for inputs. Leave inputs your controller lacks
unbound. The last column lists the function of each key per the archived 1.x
Basic Controls guide (Type A), unverified for 1.23b. A dash means the function
was not checked.

| Input | Steam binding | Function (Type A, unverified for 1.23b) |
| --- | --- | --- |
| Left stick | W, A, S, D | Move the character |
| Left stick click (L3) | F | Toggle active and passive mode |
| Right stick | I (up), K (down), J (left), L (right) | Move the camera |
| Right stick click (R3) | V | Change the camera mode |
| D-pad | Arrow keys | Move the menu anchor; target nearest left or right; filter targets up or down |
| A | Enter | - |
| B | Escape | Cancel |
| X | Space | Open the chat prompt |
| Y | G, only if assigned in game | G is not a Type A default |
| L1 | Tap X, hold R | Toggle walking; toggle auto-run |
| R1 | Tap Tab, hold C | Change target; toggle target lock |
| L2 | Left Control | Modifier |
| R2 | Left Alt | Modifier |
| L4 | Right mouse click | Hold and drag to move the camera |
| R4 | Left mouse click | Select |
| L5 | Show Keyboard | Steam's on-screen keyboard (the Steam button plus X is a fallback, unverified here) |
| R5 | Take Screenshot (optional) | - |
| View (Select) | M | Open the map |
| Menu (Start) | Home | Open the main menu |
| Left trackpad | Directional swipe: up O, down P | Zoom the camera; the mouse wheel is an alternative |
| Right trackpad | As Mouse | Move the pointer |

Gaps in this layout:

- It has no action bar keys (0 to 9, Ctrl+0 to 9, Alt+0 to 9), no Shift+Up
  or Shift+Down bar cycling, no strafe keys, and no F1 to F12 keys. Use
  abilities with the mouse or the on-screen keyboard. The launcher reserves
  F11 and F12; see [Client controls](configuration.md#client-controls).
- L2 and R2 are modifiers with no number-key partner here. Using the
  on-screen keyboard while holding a trigger is unverified.
- A trigger binding with its analog output left enabled in a template also
  emits gamepad input alongside the key. This is a caution about the layout
  contents, not a measured result.

## Action sets

A layout can hold several action sets, and Steam starts in one of them. In
Steam's gamepad-style templates, the Default set outputs gamepad buttons and is
active at launch. A gamepad-output set sends no key presses, so keyboard and
mouse bindings in another set do nothing while it is active. A tester
reported being in that set when the game did not respond. This does not
establish that an action set is the reason the game's Gamepad option is
unavailable.

Either of these arrangements keeps keyboard and mouse bindings active when the
game starts:

- Put the keyboard and mouse bindings in the set that is active when the game
  starts.
- Keep a gamepad set for the launcher and a keyboard and mouse set for the
  game, and switch to the keyboard and mouse set before you choose **Play**.

The launcher's own gamepad navigation reads gamepad input, so it needs a set
that outputs gamepad buttons. A reported layout built from a gamepad template
binds the right trackpad as a mouse in both sets, so pointer input is
available in either.

### The Change Action Set trap

Steam's Change Action Set binding is easy to trigger in game. In a
reported layout built from a gamepad template, tapping Menu sends Home, but a
long press runs Change Action Set. In
the gamepad set it moves to the next set; in the keyboard and mouse set it
returns to the previous set. Holding Menu during play can therefore switch
back to the gamepad set, and the controls stop acting as keys until you switch
again. If you bind a set switch, avoid placing it on a button you hold in
game, and check the active set in Steam's controller overlay when input stops.

## Sharing layouts

Steam's own way to reuse a layout is to export it as a Personal layout, or to
publish it as a Community layout. For a non-Steam shortcut, community reports
describe temporarily renaming the shortcut to a title that has a Community
layout, saving that layout as a Personal layout, and renaming the shortcut
back. This is community-reported and unverified here.

Steam ties each layout to a controller type and hides layouts made for other
types. A layout built on one device may not appear on another, so rebuild it
on each device from the table. Exported layout files are not a supported
install format for this launcher.

## Troubleshooting

- The character does not move: check the active action set first.
- Keys type text instead of acting: the chat prompt is open. Press Escape.
- The layout is missing: it belongs to one shortcut. Select the layout for the
  shortcut that starts the launcher, and check whether the shortcut was
  renamed.
- The game's Gamepad option is unavailable, or the controller is not detected:
  see [Controller not detected in Gaming Mode](troubleshooting.md#controller-not-detected-in-gaming-mode).
