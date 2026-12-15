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
