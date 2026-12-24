// Native Linux SDL and browser gamepads share one standard button layout.
export function createGamepadSource(invoke, browserGamepads, reportError = console.warn) {
  let nativeSupported = Boolean(invoke);
  let current = [];
  return {
    current: () => current,
    async read() {
      if (nativeSupported) {
        try {
          const pads = await invoke('get_launcher_gamepads');
          if (Array.isArray(pads)) {
            current = pads.map(pad => ({
              ...pad,
              connected: true,
              mapping: 'standard',
              buttons: pad.buttons.map(pressed => ({ pressed, value:pressed ? 1 : 0 })),
            }));
            return current;
          }
          nativeSupported = false;
        } catch (error) {
          nativeSupported = false;
          reportError('Native controller input unavailable; using browser gamepads.', error);
        }
      }
      try { current = [...browserGamepads()]; }
      catch { current = []; }
      return current;
    },
  };
}
