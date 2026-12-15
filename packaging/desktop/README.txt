TorrentNG Desktop
=================

Run `torrentng-desktop` (or TorrentNG.exe / TorrentNG.app). On first launch pick:

  * This computer  - the bundled engine (`torrentngd`, next to this app) is started
                     on loopback only and stopped when you choose Quit.
  * Another machine - enter the URL and API token of a TorrentNG server.

Try a practice download at setup or in Tools. It uses two temporary libraries
on this computer. Practice and ordinary downloads run without Python.
Keep the tools folder for optional tasks such as creating torrents and
backups. Those helpers need Python 3.11 or newer. Set TORRENTNG_PYTHON to an absolute interpreter path
to use a virtual environment. See the desktop guide below for additional
dependencies. Desktop jobs stop on Quit. A separate server keeps its own scheduled jobs.

Portable Linux users can run python3 -I manage.py install from the verified
bundle. Launch TorrentNG from the menu or run ~/.local/bin/torrentng-desktop.
Use install --no-menu to skip the menu entry. Quit before upgrading. Use
rollback or uninstall in place of install to switch back or remove managed
binaries. Session data is separate. See the guide before downgrading.

Settings live in:
  Linux    ~/.config/torrentng-desktop/config.toml
  macOS    ~/Library/Application Support/TorrentNG Desktop/config.toml
  Windows  %APPDATA%\TorrentNG Desktop\config.toml

Docs: https://github.com/snapetech-org/TorrentNG/blob/main/docs/DESKTOP.md

The window close button offers Minimize or Quit. Minimize leaves transfers
running. Quitting a remote session leaves the remote engine running.
Open multiple .torrent files or magnet links to review them in one window.
On Linux the Debian package and portable installer register TorrentNG as a
choice. Set defaults in your desktop settings. On Windows
extract the archive to its final location and run .\Register-TorrentNG.ps1
in PowerShell. Select your preferred defaults in Windows Settings. Run
.\Register-TorrentNG.ps1 -Remove before moving or uninstalling the app.

Windows installation
  Choose the file ending in -install.exe for a current-user installation
  with a Start menu shortcut and an entry in Installed apps. Close the
  client before updating. Select file and magnet defaults in Windows Settings.
  The ZIP is also available for portable use. Check the publisher before
  running downloaded programs.

macOS installation
  Open the disk image and drag TorrentNG into Applications. A notarized
  installer package is also available on production-signed builds.
