import { spawn, execFile } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, realpath, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as wait } from 'node:timers/promises';
import { promisify } from 'node:util';
import { exercise, macSpeech } from './checks.mjs';
import guidepup from '@guidepup/guidepup';

const run = promisify(execFile);
const mac = process.platform === 'darwin';
const reader = mac ? guidepup.voiceOver : guidepup.nvda;
const label = mac ? 'VoiceOver' : 'NVDA';
let stage = 'startup';

// Check the OS keyboard focus separately from what the reader announced.
// Never type into a different process, or into an unprotected text field.
async function checkFocus(app, secure, activate = false) {
  if (!app.pid || app.exitCode !== null || app.signalCode !== null)
    throw Error('desktop exited');
  const pid = app.pid;
  const code = mac ? `
    tell application "System Events"
      set targetProcess to first application process whose unix id is ${pid}
      tell targetProcess
        ${activate ? 'set frontmost to true' : ''}
        if not frontmost then error "lost focus"
        ${secure ? `set itemWithFocus to value of attribute "AXFocusedUIElement"
        if (value of attribute "AXSubrole" of itemWithFocus) is not "AXSecureTextField" then error "unprotected"` : ''}
      end tell
    end tell
  ` : `
    $ErrorActionPreference = 'Stop'
    Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
    ${activate ? '(New-Object -ComObject WScript.Shell).AppActivate(' + pid + ') | Out-Null' : ''}
    $item = [System.Windows.Automation.AutomationElement]::FocusedElement
    if ($null -eq $item -or $item.Current.ProcessId -ne ${pid}) { exit 2 }
    ${secure ? 'if (-not $item.Current.IsPassword) { exit 3 }' : ''}
  `;
  const args = mac ? ['-e', code] : ['-NoProfile', '-NonInteractive', '-Command', code];
  await run(mac ? '/usr/bin/osascript' : 'powershell.exe', args, {
    timeout: 10000, windowsHide: true,
  });
}

// The automation library suppresses failures while polling VoiceOver.
// Ask the native reader directly so a denied read fails with a useful
// diagnostic. No transcript, window title or arbitrary error is printed.
async function sampleSpeech(multiple) {
  const script = `
    set samples to ""
    tell application "VoiceOver"
      repeat ${multiple ? 12 : 1} times
        with timeout of 3 seconds
          with transaction
            set phraseText to content of last phrase
          end transaction
        end timeout
        if phraseText is not missing value then set samples to samples & (phraseText as text) & linefeed
        ${multiple ? 'delay 0.09' : ''}
      end repeat
    end tell
    return samples`;
  try {
    const { stdout } = await run('/usr/bin/osascript', ['-e', script], { timeout: multiple ? 45000 : 5000 });
    return stdout.split(/\r?\n/).map(line => line.trim()).filter(Boolean);
  } catch (error) {
    const diagnostic = error.stderr ?? '';
    const operation = multiple ? 'post-input VoiceOver speech' : 'baseline VoiceOver speech';
    if (/-1743|not authorized/i.test(diagnostic))
      stage = operation + ': automation permission denied';
    else if (error.killed || /-1712|timed out/i.test(diagnostic))
      stage = operation + ': read timed out';
    else
      stage = operation + ': read failed';
    throw Error('speech unavailable');
  }
}

async function main() {
  if (!mac && process.platform !== 'win32') throw Error('unsupported platform');
  const binary = await realpath(process.argv[2]);
  const dir = await mkdtemp(join(tmpdir(), 'tng-reader-'));
  try {
    stage = 'starting the reader';
    // The Mac adapter samples speech itself, including the pre-input baseline.
    await reader.start(mac ? { timeout: 45000, capture: false } : { timeout: 45000 });
    try {
      stage = 'starting the app';
      const app = spawn(binary, [], {
        stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, TORRENTNG_DESKTOP_CONFIG_DIR: dir },
      });
      let graphicsError = false;
      for (const stream of [app.stdout, app.stderr]) {
        stream.on('data', chunk => {
          if (/glutin|opengl|pixel format|renderer|graphics context/i.test(chunk.toString())) graphicsError = true;
        });
      }
      await once(app, 'spawn');
      try {
        stage = 'activating the test window';
        for (let attempt = 0; ; attempt++) {
          await wait(1000);
          try {
            await checkFocus(app, false, true);
            break;
          } catch (err) {
            if (app.exitCode !== null || app.signalCode !== null) {
              stage = 'desktop exit ' + app.exitCode + (graphicsError ? ' (graphics startup)' : '');
              throw err;
            }
            if (attempt >= 15) throw err;
          }
        }
        await wait(2500);
        stage = 'locating remote mode';
        const focused = secure => checkFocus(app, secure);
        const speech = mac ? macSpeech(reader, sampleSpeech, focused,
          result => console.log('VoiceOver focus check', result)) : reader;
        await exercise(speech, focused, message => {
          console.log(label, 'PASS', message);
          stage = 'after ' + message;
        }, () => wait(450));
      } finally {
        if (app.exitCode === null && app.signalCode === null) {
          const exit = once(app, 'exit');
          app.kill('SIGKILL');
          await exit;
        }
      }
    } finally {
      await reader.stop();
    }
  } finally {
    await rm(dir, { recursive: true, force: true, maxRetries: 5 });
  }
}

main().catch(err => {
  // Errors from native readers can include spoken content and OS window names.
  const safe = /^(?:missing |reverse focus|unmasked token|stale speech)/.test(err.message);
  console.error(label, 'FAILED', stage, safe ? err.message : 'check native setup and focus');
  process.exitCode = 1;
});
