# TorrentNG Desktop

TorrentNG Desktop is a native app for Linux, macOS, and Windows. It is written
in Rust with [egui](https://github.com/emilk/egui) and does not embed a browser
or the React WebUI. It looks like the WebUI (same palette, layout, and status
vocabulary) and uses very little memory and CPU.

![TorrentNG Desktop in the dark theme, with a torrent selected and its details open](assets/torrentng-desktop-dark.png)

The light theme uses the same palette as the WebUI's light mode:

![TorrentNG Desktop in the light theme, showing a library of torrents](assets/torrentng-desktop-light.png)

## Which TorrentNG part do I need?

| Name | Binary / source | What it is | Pick it when |
|---|---|---|---|
| **TorrentNG Desktop** | `torrentng-desktop` · `crates/torrentng-desktop` | Native app. Bundles the engine for local use and can connect to a server. | You want a torrent app on this computer. |
| **TorrentNG Server** | `torrentngd` · `crates/torrentngd` + `webui/` | Headless engine with the browser WebUI and REST/SSE/qBittorrent-compatible APIs. Also called "the Engine" or "the native client" in older docs. | You run torrents on a NAS, home server, or seedbox. |
| **TorrentNG WebUI Bridge** | `torrentng` · `sidecar/` | A browser WebUI and API for qBittorrent, rTorrent, Transmission, or Deluge. It replaces ruTorrent or the client's own web interface and adds the qBittorrent-compatible API for *arr tools, while your client keeps running transfers. Also called "the compatible-client service" or "sidecar". | You keep an existing client. |

Directory and crate names are unchanged for compatibility; only the
user-facing names are unified. The Desktop app and the Server are the same
engine and the same API, so a Desktop app can manage a remote Server.

```text
Desktop app ──(loopback, bearer token)──► torrentngd  ◄── browser WebUI
     └──────(LAN/VPN, bearer token)─────► torrentngd (remote server)
```

## Install

Download from the [releases page](https://github.com/snapetech-org/TorrentNG/releases)
and verify against `SHA256SUMS-<tag>.txt`.

| OS | File | Install |
|---|---|---|
| Debian / Ubuntu | `torrentng-desktop_<version>_{amd64,arm64}.deb` | `sudo apt install ./torrentng-desktop_*.deb` |
| Any Linux | `torrentng-desktop-<tag>-linux-{x86_64,aarch64}.tar.gz` | Extract and run `torrentng-desktop`. |
| macOS (Apple silicon) | `torrentng-desktop-<tag>-macos-aarch64.dmg` | Drag **TorrentNG** to Applications. |
| macOS (Apple silicon, signed releases) | `torrentng-desktop-<tag>-macos-aarch64.pkg` | Check the publisher and open the installer. |
| Windows | `torrentng-desktop-<tag>-windows-x86_64-install.exe` | Check the publisher and install for your account. |
| Windows portable | `torrentng-desktop-<tag>-windows-x86_64.zip` | Extract and run `TorrentNG.exe`. |
| Windows x64 (Chocolatey) | `torrentng` | After community approval, run `choco install torrentng` in an elevated shell. Launch `TorrentNG` and upgrade with `choco upgrade torrentng`. |

Every bundle contains the matching `torrentngd`, so Local mode works with no
extra setup. Linux needs a working OpenGL/EGL driver (`libgl1`/`libegl1`) and
`libxkbcommon`; Wayland and X11 are both supported. Development builds on macOS can use
ad hoc signing. A trusted release requires notarization and a stapled ticket.
Check the [signing instructions](../packaging/desktop/SIGNING.md) before
installing. The presence of an installer alone gives no publisher assurance.

### Portable Linux upgrades

Verify the download, unpack it and quit Desktop. From the extracted directory
run `python3 -I manage.py install` to install this version under your home
directory. Open **TorrentNG** from the application menu or launch
`~/.local/bin/torrentng-desktop`. The installer adds the app as a choice
for .torrent files and magnet links. Use your desktop settings to change
the default. To skip the menu entry, run `python3 -I manage.py install --no-menu`.

Running the install command in a newer bundle retains the old program
and switches the launcher. Run
`python3 -I manage.py rollback` to switch back to the previous program, or
`python3 -I manage.py uninstall` to remove the managed builds. The manager also
lives under `~/.local/share/torrentng-desktop-releases/current/`.

These commands manage portable binaries and the per-user menu entry.
They preserve edited shortcuts, sessions, settings, downloads and unrelated
files. They stop on a modified bundle or conflicting launcher. Stored builds use additional disk space until uninstalled. Back up your
session before upgrading. Downgrading the executable does not reverse a database
migration. Use your distribution package manager for a .deb installation.

### Verify signatures

Check which signatures are actually present for the release. A Linux `.sig`
sidecar can be checked with an independently trusted PEM public key using
`openssl dgst -sha256 -verify trusted.pem -signature package.sig package`.
Substitute the full filenames. The [packaging guide](../packaging/desktop/SIGNING.md)
describes the build options. Local signing support alone does not mean a published
release is signed or notarized.

## First run

Choose where torrents run:

- **This computer** starts the bundled engine on `127.0.0.1` (random port,
  random per-launch token) and stops it when you choose Quit. Choose the
  finished-download folder; leaving it blank uses the displayed default under
  `~/Downloads/TorrentNG`. Peer port, memory cap, engine detection, and autostart
  use their defaults and can be changed later under ⚙ **Settings**. The local
  engine owns transfers, storage, and files on this computer.
- **Another machine** takes the Server URL and an API token (the value of
  `auth.api_tokens` / `TORRENTNGD_API_TOKEN` on the server). Put the server
  behind HTTPS when it is not on a trusted network. The remote Server owns
  transfers, storage, and files; Desktop stores only its connection details.

This Desktop selector supports the bundled local `torrentngd` or a remote
TorrentNG Server. It does not connect to the separate **WebUI Bridge** service
for rTorrent, qBittorrent, Transmission, or Deluge. For those existing clients,
open the Bridge's browser WebUI and configure its adapter there; the original
client continues to own transfers and storage. See [deployment paths](DEPLOYMENT.md).

In **Settings → Another machine → Saved servers**, enter a profile name,
HTTPS endpoint (HTTP is allowed on loopback), server download root and
private token file. Save, select **Use profile**, then apply Settings.
Desktop and [the operator tools](OPERATOR_JOBS.md) share `targets.toml` in
the Desktop configuration directory. A saved profile records a reference.
Reconnecting reads the current credential, so replacing the token file
does not require editing Desktop settings. Reselect the server after an
address change. Manual entry still saves a token in the local config.

Change the connection in **Settings**. The close button offers **Minimize**
to keep the local engine running or **Quit** to stop it. A remote daemon
continues running when the app exits.

## Language and accessibility

Select English, French, German or Spanish during setup or under **Settings**.
The choice applies to common controls, setup, transfer states and file selection.
Some messages, advanced tools and server responses remain in English. Names,
paths and API values are unchanged. Increase **Interface size** up to 200%
in **Settings**. Scroll horizontally for toolbar actions on narrow screens.

Desktop enables AccessKit by default. Linux communicates through AT-SPI.
For a minimal Linux build without the bridge, pass `--no-default-features`.
Windows and macOS retain their native bridges. In an isolated Linux session
the [AT-SPI check](../scripts/desktop_atspi.py) inspects the download folder,
uses Tab and Space to select a remote server and checks for the URL and
protected token controls. Use a fresh session because the test sets the
desktop accessibility flags. The Rust tests also check all four setup
languages and ensure the token value never enters the accessibility tree.
At high zoom, setup stacks labels over their fields and follows keyboard
focus as you tab. The `--large-text` test checks the entire focused URL,
token, practice and Continue controls fit in a 760 × 420 window at 200% zoom.

The optional Orca run uses a fresh profile and a synthetic token. It pauses
at each control and checks Orca’s English speech log after shutdown. Use a
disposable graphical test host with Orca 48, Xvfb, D-Bus, xdotool, AT-SPI
and Python pyatspi. The debug log can contain window activity. Run the test
only in an isolated session.

```sh
cargo build --locked --manifest-path crates/torrentng-desktop/Cargo.toml
xvfb-run -a -s '-screen 0 1280x960x24' dbus-run-session -- \
  /usr/bin/python3 scripts/desktop_atspi.py \
  crates/torrentng-desktop/target/debug/torrentng-desktop --orca --large-text
```

In the Linux guest, Orca announced the remote option, server address and
protected token field at a measured pace. Forward and reverse bursts moved
focus correctly and left the token masked. Rapid tabbing can skip intermediate
announcements. These checks cover text sent for speech. Listening tests and
navigation through a complete download remain open.

### Test a private tracker edit with AT-SPI

Use a disposable Linux desktop with pyatspi, xdotool, a US keyboard layout
and an isolated Xvfb display and D-Bus session. Run from the repository
root with the default Cargo target directories. The [tracker test](../scripts/desktop_tracker_atspi.py)
creates two paused private torrents with fictional tracker addresses.
It selects both, enters the URLs through the keyboard, checks the password
roles and masked values, reviews the selected hashes and applies the
changes. A reverse preview checks the result without another write.

```sh
cargo build --locked -p torrentngd
cargo build --locked --manifest-path crates/torrentng-desktop/Cargo.toml
xvfb-run -a -s '-screen 0 1720x1024x24' dbus-run-session -- \
  /usr/bin/python3 scripts/desktop_tracker_atspi.py \
  crates/torrentng-desktop/target/debug/torrentng-desktop target/debug/torrentngd
```

### NVDA and VoiceOver qualification

The [native reader workflow](../.github/workflows/desktop-screen-readers.yml)
uses isolated Windows and Mac workers. It requires the real reader, an
interactive desktop and OS accessibility permission. It fails on silent
or stale output, a missing protected-field announcement, a spoken test
token, focus leaving the app or an incorrect reverse focus target.
The test uses a new configuration and stops before connecting. It prints
the completed checks without recording a transcript.

On 15 December 2026 the [Windows Server 2022 job](https://github.com/snapetech-org/TorrentNG/actions/runs/49583191145/job/152679986688)
passed all four first-run checks with NVDA. It used a software OpenGL
renderer on the hosted display. The job drove the native app, checked the
OS password flag and inspected speech output before and after refocusing.

The [first macOS 15 test](https://github.com/snapetech-org/TorrentNG/actions/runs/49580996458/job/152672051804)
failed to observe a fresh announcement for the remote option. The
[revised check](https://github.com/snapetech-org/TorrentNG/actions/runs/49591718862)
samples VoiceOver after each key. It labels descriptions requested from
VoiceOver separately when automatic announcements lack a field name. A
prompted description tests keyboard access. Record spontaneous speech
separately when qualifying the user experience.

For a local run use a disposable English test account with a graphical
session. Build Desktop first. Use Node 24 or newer in `scripts/readers`.
The setup tool changes reader preferences. On Mac grant Accessibility and
Automation to the test session through System Settings. Keep OS protections
enabled. Close other apps before starting.

```sh
npm ci --ignore-scripts
npm test
npx --no-install guidepup setup --macos-ignore-tcc-db
npx --no-install guidepup install
node run.mjs ../../crates/torrentng-desktop/target/debug/torrentng-desktop
```

Append `.exe` on Windows. The Node tests use synthetic transcripts to test
the checks themselves. Only the final command drives the native reader.
Confirm audible speech, interruption behaviour, error recovery and full
download navigation with a listener before claiming end-to-end coverage.

## Your first download

1. Use **Add**, paste a magnet or HTTP torrent link, or drop one or more
   .torrent files on the window. A second launch forwards its inputs to the
   running app for review. On Windows run the bundled
   `Register-TorrentNG.ps1` to register the app in Default apps. Linux desktop
   entries advertise file and magnet support.
2. For a local engine use **Browse** to choose a folder under the configured
   download root. A remote server expects paths on the server itself.
3. Use **Choose files** to stage a batch paused. Magnets can contact peers
   for metadata. Narrow the list by folder and text before selecting matches.
   **Leave paused** finishes review for one item. **Review later** keeps a
   reminder in **Reviews & jobs**. Recovered reviews default to saving paused.
   Only acknowledged hashes persist. Check the library before retrying an
   upload interrupted before acknowledgement.
4. Use **Speed** for global rates and **Queue** to move selected items.
   The Files tab shows verified progress and lets you change priorities.
   **Check transfer** in General requests diagnostics. You can copy a location,
   reveal a local folder and copy a public magnet without tracker URLs.
5. A finished download can continue uploading. **Stop** pauses sharing.
   Removing only the torrent keeps the payload. Shared paths are protected
   by the server when you request deletion.

`Ctrl/Cmd+N` adds, `Ctrl/Cmd+F` searches, `Ctrl/Cmd+A` selects the loaded rows,
and `Delete` opens removal confirmation.

Settings are stored (mode 0600) at:

| OS | Path |
|---|---|
| Linux | `~/.config/torrentng-desktop/config.toml` |
| macOS | `~/Library/Application Support/TorrentNG Desktop/config.toml` |
| Windows | `%APPDATA%\TorrentNG Desktop\config.toml` |

The local engine's session database, `engine-config.toml` (holds the launch
token, mode 0600) and `engine.log` live in the app data directory next to it
(`~/.local/share/torrentng-desktop` on Linux). `TORRENTNG_DESKTOP_CONFIG_DIR`
and `TORRENTNG_DESKTOP_DATA_DIR` override both.

An API token entered manually is stored in `config.toml` in plain text, protected only
by file permissions. Use a dedicated token with the access you intend.

## Try it before adding your own files

Choose **Try a practice download** at setup, or open **Tools → Try a download**
and select **Run**. Two temporary engines exchange a small two-file download
using a local tracker. No Python installation is needed. The test restarts the receiver partway through, checks the
bytes and removes both temporary libraries on exit. Normal peer listener settings
still apply. It does not join a public swarm. [Practice details](PRACTICE.md)

## Find finished downloads

Open **Recent completions** to see downloads that entered seeding with no
remaining bytes among the server's latest 200 state changes. The window shows
UTC times. For entries outside the current view, use **Find in library** or copy
the hash. A recheck that rediscovers existing data does not create an alert.

Enable **Alert me when selected files are ready** in Settings for a check every
30 seconds, including while minimized. The first successful check sets a
baseline. Desktop saves the last alert position for each backend. A gap
beyond the latest 1,000 stored state changes can cause missed alerts. Alerts request attention from the desktop and omit file names. On Linux
they also use /usr/bin/notify-send when available. On macOS they request a
notification through the system. On Windows the taskbar signals attention
and Windows PowerShell requests a notification without file names.
Desktop must be running. System settings may suppress alerts.

## Check a previous operation

**Reviews & jobs** keeps the latest 100 accepted storage job IDs on this
device. Use **Check status** to read the server result without submitting a
second move or removal. A server that has pruned the job may be unable to
supply a result. Check the library and destination before retrying.

## Remove entries safely

Check the names in the removal window. **Remove and keep files** gives you
eight seconds to undo before the request is sent. **Delete files permanently**
has no undo. Desktop checks ownership before enabling deletion and again before
submitting. If the server cannot check the whole selection, or any file is
shared, you can still remove entries while keeping their files. Preview up to
1,024 torrents at a time. Free-space estimates exclude unmeasured files and
hardlinks. Snapshots and reflinks can reduce actual savings.

## Edit a transfer

Select one torrent and open **Details → Edit**. You can change the library
name, assign or clear a category, add or remove a tag, or move the data to a
folder on the connected server. Changing the name or category alone leaves the
files in place. Use **Move data** to change their location. A pending move can
take longer than the dialog waits. Check the job ID on the server before retrying.

Tracker entries show their host and position. Paste a complete replacement URL
from the tracker if needed. Keep the last tracker on a private torrent. Actions
the connected server does not advertise are disabled. If another client changes
the metadata, reopen the editor and review the new values before submitting.

To [rotate a private tracker URL](REMOTE_CONTROL.md#review-private-tracker-rotations)
for up to 256 selected torrents, use **Private trackers** on the toolbar.
This editor works directly with the daemon. Both announce fields are masked.
Review the site, port, hashes and tiers before applying. Changes are committed
one torrent at a time. Check the report before retrying an interrupted batch.

## Desktop tools

The packaged desktop includes the matching helper scripts. They need Python
3.11 or later on your PATH. Set `TORRENTNG_PYTHON` to the absolute path of a
trusted Python executable to use a virtual environment. Python is optional for
ordinary downloads, scheduling and practice. Install additional packages in that same environment for
the features you use. The launcher ignores `PYTHONPATH`.

- [Create, migrate or find files](LIBRARY_TOOLS.md) with Python libtorrent.
  [Seed existing files](LIBRARY_TOOLS.md#seed-existing-files) checks an exact
  layout and starts sharing after confirmation and a local engine recheck.
  The same bindings are required for sending to another server and publishing a media copy.
- [Make or restore an encrypted backup](BACKUP_RESTORE.md) with pyrage.
  Restore into a new folder, verify it and keep the old session until the new one works.
- [Run jobs and check a server](OPERATOR_JOBS.md). Feed checks need defusedxml.
  Use **Support report** to review and copy selected sections locally.

Open **Tools** and choose a task. For tasks with a preview, review the result
before confirming the write. A private key is created directly after confirmation.
Jobs that use the local engine take its credentials from the local configuration.
Server profiles use separate credentials. Check the target, especially when
Desktop is displaying a remote library.

You can repeat watch, feed and quiet-hours jobs while Desktop is running. Quitting
stops repetition. Current rate limits stay in effect until the next schedule
update or a manual change. If a submission was interrupted, check the receipt
and the server before retrying. For unattended operation see the command-line
examples in the jobs guide.

## How it stays light

- **Windowed table.** Only a page of rows around the viewport is held. Sorting,
  filtering, and pagination happen on the server (`GET /api/v1/torrents`), so a
  100k-torrent library costs the same memory as a 100-torrent one.
- **Deltas, not polling.** After each page the app opens
  `GET /api/v1/events?last_known_revision=<page revision>`, so the server sends
  only changes. In-window changes patch rows in place; additions and removals
  trigger one debounced page refetch. A stale cursor makes the app reload its
  window rather than ingest a full snapshot.
- **Rates for visible rows only.** `GET /api/v1/torrents/live` is polled every
  2 s for the (≤128) visible rows.
- **Idle means idle.** egui repaints only on input or data; while the window is
  minimized normal transfer polling stops, incoming deltas are ignored (the stream stays
  connected), and the app refreshes once when restored. If the delta stream is
  unavailable the app falls back to a slow page refresh.
- **No GPU stack.** The `glow` (OpenGL) backend is used instead of `wgpu`.
- **Quiet when nothing changes.** The controller remembers what it last gave
  the UI and drops identical transfer totals, facet counts, live rates, pages,
  and SSE deltas that do not change a visible row. Every event wakes the UI, so
  an idle library causes no redraws.
- **Engine isolation.** The engine is a separate child process, so a UI crash
  cannot corrupt torrent state and the guarantees in
  [CRASH_SAFETY.md](CRASH_SAFETY.md) are unchanged. Quitting the local app closes
  a private pipe and waits up to 15 seconds for the engine to stop cleanly.
  The pipe also closes if Desktop is killed. At the next launch the app
  checks any remaining `engine.pid` record and only stops the process if it
  still answers with that launch's token.

### Measured footprint

Release build, connected to an engine holding 2,085 torrents, on a virtual
display with Mesa's *software* renderer (no GPU, so GL cost is at its worst):

| | |
|---|---|
| Idle CPU (20 s, nothing changing) | 2-4 ticks, about 0.1-0.2 % of one core |
| Resident memory after start | about 116 MB |
| After scrolling the whole list | about 130 MB (does not grow with library size) |

Most of that memory is the GL stack and font atlas, not torrent data. These are
single-machine measurements, not release gates; results on a real GPU were not
measured.

The engine has its own limits: a Local engine's metadata cap scales with the
memory setting (`memory_cap_mb / 8`, at least 32 MB). Libraries of thousands of
small torrents need a larger cap than the 256 MB default.

## Current limits

Desktop covers adding, starting, pausing, checking, reannouncing and removing
transfers. It includes search, filters, sorting, file selection and tracker
controls. For time-limited speed changes, open **Automation**, set a timer
and [enable the local schedule](OPERATOR_JOBS.md#live-changes-and-one-off-limits).

- Desktop speaks the native `torrentngd` API. For **WebUI Bridge** use
  the browser interface served by the bridge.
- Use the WebUI or engine configuration to manage RSS and workflow definitions,
  ratio groups, server storage policies and crash-safety settings.
- System tray, start-at-login and platform-specific handling of file associations
  vary by package. See the installation instructions above.
- Production signatures depend on the signing identities available to each release.

## Build from source

```sh
cargo build --release --manifest-path crates/torrentng-desktop/Cargo.toml
cargo build --release -p torrentngd        # put it next to the app for Local mode
```

The crate is a standalone Cargo workspace (like `sidecar/`) so the GUI
dependency tree does not affect the engine's lockfile, MSRV, or CI. Tests:

```sh
cargo test --manifest-path crates/torrentng-desktop/Cargo.toml
# plus the end-to-end test that launches a real engine:
TORRENTNGD_BIN=$PWD/target/debug/torrentngd \
  cargo test --manifest-path crates/torrentng-desktop/Cargo.toml --test engine_roundtrip
```

Theme tokens live in `crates/torrentng-desktop/src/theme.rs` and are the
default `tng` palette from `webui/src/themes.ts`; update both together.

## Troubleshooting

- **"torrentngd was not found"**: the engine must sit next to the app (or in
  `../lib/torrentng-desktop/`, or on `PATH`). Set its path in Settings.
- **Engine exits at start**: the error dialog shows the tail of `engine.log`.
  A busy peer port is the usual cause; change it in Settings.
- **"Authentication failed"** (remote): the server rejected the token; check
  `auth.api_tokens` on the server.
- **Blank window on Linux**: install Mesa/GL drivers. To force X11 on a Wayland
  session, start it with `WAYLAND_DISPLAY=` unset.
