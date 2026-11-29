# Native launch ticket fixtures

Each file is one ticket line as the native client reads it from stdin. They are
authored here and copied, byte for byte, into clients that read the ticket.
Change them here first.

- `windowed.json`: a loopback profile in windowed mode with no DAT packages.
- `borderless-overlays.json`: an HTTPS profile in borderless mode with two DAT
  roots and two selected addons.

`@ROOT@` stands for one absolute directory prefix. A test replaces every
occurrence with a prefix that is absolute on its host and needs no JSON escape,
such as `/bhc-fixture` or `C:/bhc-fixture`. The `session_id` is a placeholder,
not a credential.

The planner tests are in
[`src/platform/native/tests.rs`](../../../src/platform/native/tests.rs). See
[Native client hand-off](../../../docs/handshake.md#native-client-hand-off).
