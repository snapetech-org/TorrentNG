// Only process speech collected after each key. Never print a transcript.
const token = 'vexquill';
const compact = value => value.toLowerCase().replace(/[^a-z0-9]/g, '');

export async function exercise(reader, checkFocus, report, settle) {
  let history = '';
  async function input(key, isText = false) {
    await checkFocus(isText);
    await reader.clearSpokenPhraseLog();
    if ((await reader.spokenPhraseLog()).some(Boolean)) throw Error('stale speech');
    if (isText) await reader.type(token);
    else await reader.press(key);
    await settle();
    const spoken = compact((await reader.spokenPhraseLog()).join(' '));
    history += spoken;
    if (history.includes(token) || /vexq|quill/.test(history)) throw Error('unmasked token');
    return spoken;
  }

  async function tabTo(label) {
    for (let i = 0; i < 12; i++) {
      const speech = await input('Tab');
      if (speech.includes(label)) return speech;
    }
    throw Error('missing focus announcement');
  }
  function requireProtected(speech) {
    if (!speech.includes('apitoken') || !/secure|protected|password/.test(speech))
      throw Error('missing protected field announcement');
  }

  await tabTo('anothermachine');
  report('remote radio button announced');
  await input('Space');
  await tabTo('serverurl');
  report('server URL announced');
  requireProtected(await tabTo('apitoken'));
  report('protected token announced');
  await input(null, true);
  if (!(await input('Shift+Tab')).includes('serverurl'))
    throw Error('reverse focus did not return to server URL');
  requireProtected(await input('Tab'));
  await checkFocus(true);
  report('reverse focus and masked token re-entry');
}

// VoiceOver's first captured phrase can be the previous control or the key
// itself. Collect distinct post-key phrases and keep explicitly requested
// descriptions separate from spontaneous announcements. Never use an AX
// title, application text or a synthetic event as proof of speech.
export function macSpeech(reader, sample, checkFocus, diagnostic) {
  let log = [];
  async function capture(action) {
    let last = (await sample(false)).at(-1) ?? '';
    await action();
    const fresh = [];
    for (const phrase of await sample(true)) {
      if (!phrase || phrase === last) continue;
      last = phrase;
      fresh.push(phrase);
    }
    log.push(...fresh);
    return fresh;
  }
  return {
    async clearSpokenPhraseLog() { log = []; },
    async spokenPhraseLog() { return [...log]; },
    async press(key) {
      const fresh = await capture(() => reader.press(key, { capture: false }));
      if (!key.endsWith('Tab')) return;
      if (/anothermachine|serverurl|apitoken/.test(compact(fresh.join(' ')))) {
        diagnostic('spontaneous field announcement');
        return;
      }
      // Query the actual keyboard focus when VoiceOver is tracking a
      // different cursor. The key still has to move focus in the application.
      await checkFocus(false);
      const description = await capture(() => reader.perform(
        reader.keyboardCommands.describeItemWithKeyboardFocus, { capture: false }));
      diagnostic(description.length ? 'requested focus description' :
        fresh.length ? 'unrelated announcement' : 'no fresh speech');
    },
    async type(text) {
      for (const ch of text) {
        await checkFocus(true);
        const fresh = await capture(() => reader.type(ch, { capture: false }));
        if (fresh.some(phrase => compact(phrase) === ch)) throw Error('unmasked token');
      }
    },
  };
}
