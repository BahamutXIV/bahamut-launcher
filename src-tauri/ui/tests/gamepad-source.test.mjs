import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createGamepadSource } from '../js/gamepad-source.js';

test('SDL input works when the browser Gamepad API exposes nothing', async () => {
  const buttons = Array(17).fill(false);
  buttons[0] = buttons[12] = true;
  let pads = [{ index:42, id:'Steam Controller', axes:[-1, 0, 0, 0], buttons }];
  const source = createGamepadSource(async command => {
    assert.equal(command, 'get_launcher_gamepads');
    return pads;
  }, () => []);
  const [pad] = await source.read();
  assert.equal(pad.index, 42);
  assert.equal(pad.buttons[0].pressed, true);
  assert.equal(pad.buttons[12].value, 1);
  assert.equal(pad.buttons[1].pressed, false);
  assert.equal(pad.axes[0], -1);
  pads = [];
  assert.deepEqual(await source.read(), []);
  assert.deepEqual(source.current(), []);
});

test('unsupported native platforms keep browser controllers without duplicates', async () => {
  const browser = { index:0, id:'Browser pad' };
  let calls = 0;
  const source = createGamepadSource(async () => { calls++; return null; }, () => [browser]);
  assert.deepEqual(await source.read(), [browser]);
  assert.deepEqual(await source.read(), [browser]);
  assert.equal(calls, 1);
});

test('native startup failures report once and safely fall back', async () => {
  let reports = 0;
  const source = createGamepadSource(async () => { throw Error('SDL unavailable'); }, () => [], () => reports++);
  assert.deepEqual(await source.read(), []);
  assert.deepEqual(await source.read(), []);
  assert.equal(reports, 1);
});
