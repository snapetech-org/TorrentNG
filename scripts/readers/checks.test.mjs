import assert from 'node:assert/strict';
import test from 'node:test';
import { exercise, macSpeech } from './checks.mjs';

const good = ['Language', 'Another machine, radio button', 'selected', 'Server URL edit',
  'API token protected edit', 'star', 'Server URL', 'API token secure text field'];

function replay(phrases, options = {}) {
  let current = [], typed = false, protectedChecks = 0;
  const reader = {
    async clearSpokenPhraseLog() { current = options.stale ? ['old text'] : []; },
    async spokenPhraseLog() { return current; },
    async press(key) {
      if (typed) assert.equal(key, 'Shift+Tab');
      typed = false;
      current = [phrases.shift() ?? ''];
    },
    async type(text) {
      assert.ok(protectedChecks);
      typed = true;
      current = options.echo ? [...text] : [phrases.shift()];
    },
  };
  return exercise(reader, async secure => {
    if (options.lostFocus) throw Error('lost focus');
    if (secure) protectedChecks++;
  }, () => {}, async () => {}).then(() => assert.equal(protectedChecks, 2));
}

test('separate announcements, focus and masking', () => replay([...good]));
test('silence cannot qualify', () => assert.rejects(replay([]), /missing focus/));
test('old speech cannot qualify', () => assert.rejects(replay([...good], { stale: true }), /stale/));
test('reject missing password role', () =>
  assert.rejects(replay(good.with(4, 'API token edit')), /protected/));
test('catch character-by-character echo', () =>
  assert.rejects(replay([...good], { echo: true }), /unmasked/));
test('require correct reverse traversal', () =>
  assert.rejects(replay(good.with(6, 'Continue button')), /reverse/));
test('abort on lost native focus', () =>
  assert.rejects(replay([...good], { lostFocus: true }), /lost focus/));

function macReplay(samples) {
  const diagnostics = [];
  const reader = macSpeech({
    keyboardCommands: { describeItemWithKeyboardFocus: 'describe' },
    async perform(command) { assert.equal(command, 'describe'); },
    async press(key) { assert.equal(key, 'Tab'); },
    async type() {},
  }, async () => samples.shift() ?? [], async () => {}, result => diagnostics.push(result));
  return { reader, diagnostics };
}

test('VoiceOver collects changed phrases following the key announcement', async () => {
  const { reader, diagnostics } = macReplay([['old'], ['old', 'tab', 'Server URL', 'Server URL']]);
  await reader.press('Tab');
  assert.deepEqual(await reader.spokenPhraseLog(), ['tab', 'Server URL']);
  assert.deepEqual(diagnostics, ['spontaneous field announcement']);
  await reader.clearSpokenPhraseLog();
  assert.deepEqual(await reader.spokenPhraseLog(), []);
});
test('VoiceOver distinguishes prompted descriptions from unprompted speech', async () => {
  const { reader, diagnostics } = macReplay([['old'], ['old'], ['old'], ['Another machine']]);
  await reader.press('Tab');
  assert.deepEqual(await reader.spokenPhraseLog(), ['Another machine']);
  assert.deepEqual(diagnostics, ['requested focus description']);
});
test('stale VoiceOver text cannot qualify even after a prompted description', async () => {
  const { reader, diagnostics } = macReplay(Array(4).fill(['Another machine']));
  await reader.press('Tab');
  assert.deepEqual(await reader.spokenPhraseLog(), []);
  assert.deepEqual(diagnostics, ['no fresh speech']);
});
test('VoiceOver rejects a spoken password character', async () => {
  const { reader } = macReplay([['protected'], ['v']]);
  await assert.rejects(reader.type('v'), /unmasked token/);
});
