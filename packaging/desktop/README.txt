TorrentNG Desktop
=================

Run `torrentng-desktop` (or TorrentNG.exe / TorrentNG.app). On first launch pick:

  * This computer  - the bundled engine (`torrentngd`, next to this app) is started
                     on loopback only and stopped when you choose Quit.
  * Another machine - enter the URL and API token of a TorrentNG server.

Settings live in:
  Linux    ~/.config/torrentng-desktop/config.toml
  macOS    ~/Library/Application Support/TorrentNG Desktop/config.toml
  Windows  %APPDATA%\TorrentNG Desktop\config.toml

Docs: https://github.com/snapetech-org/TorrentNG/blob/main/docs/DESKTOP.md

The window close button offers Minimize or Quit. Minimize leaves transfers
running. Quitting a remote session leaves the remote engine running.
Open multiple .torrent files or magnet links to review them in one window.
On Linux install the desktop entry to register these choices. On Windows
extract the archive to its final location and run .\Register-TorrentNG.ps1
in PowerShell. Select your preferred defaults in Windows Settings. Run
.\Register-TorrentNG.ps1 -Remove before moving or uninstalling the app.
