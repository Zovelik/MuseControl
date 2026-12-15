# MuseControl

A native remote control for the Onkyo TX-RZ50 receiver, for Windows and Linux:
every function of the receiver over the network (eISCP), and your own music
(MP3, WAV, FLAC) played on it from the PC.

Rust, with a [Slint](https://slint.dev) user interface.

Site: <https://zovelik.github.io/MuseControl/> (the `gh-pages` branch).

## Status

Version 0.3.2: tuner, music of the PC (by album, artist, genre or track), the
PC's own sound, inputs and zones, listening modes and the receiver's settings,
in French or English, updated from the application itself. See `CHANGELOG.md`.

## Install

From the assets of a [release](../../releases):

- **Windows, installer**: `MuseControl-<version>-x64.msi`. It installs for all users in
  Program Files (or for you only: `msiexec /i MuseControl-<version>-x64.msi
  MSIINSTALLPERUSER=1`), adds MuseControl to the Start menu and, if chosen, to the
  desktop; Apps & features removes it. A newer installer replaces the older version
  (closing the program first). The programs are not signed yet: Windows SmartScreen
  warns on first run ("More info", then "Run anyway").
- **Windows, portable**: `MuseControl-<version>-x64-portable.zip`, unzip anywhere and run
  `musecontrol.exe`. Settings live in `%APPDATA%\MuseControl` either way; "Lancer avec
  Windows" is in the application's Réglages.
- **Linux, AppImage**: `MuseControl-<version>-x86_64.AppImage`, make it executable and run.
- **Linux, archive**: `MuseControl-<version>-x86_64-linux.tar.gz`, a `bin` and `share`
  tree to copy under `/usr/local` or `~/.local`.
- **Arch Linux**: `packaging/arch/PKGBUILD` builds the release's source archive
  (`makepkg -si` in a folder holding it).

`SHA256SUMS.txt` lists the checksums of every file.

### Building the packages

- Windows: `packaging\windows\build.ps1` (WiX Toolset 5 and its UI and Util
  extensions, see the script) writes the .msi and the .zip in `dist\`.
- Linux: `sh packaging/linux/build.sh` writes the AppImage and the archive in `dist/`
  (packages: `libxkbcommon-dev libfontconfig1-dev libfreetype-dev libxdo-dev
  libasound2-dev libudev-dev libwayland-dev libx11-xcb-dev libxcursor-dev
  libxrandr-dev libxi-dev libgl1-mesa-dev`).
- The icon: edit `assets/icon/icon.svg` (`icon-small.svg` below 32 px), then
  `cargo run -p icon`.

### Cutting a release

1. Set the new version in `Cargo.toml` (`[workspace.package] version`) and
   `pkgver` in `packaging/arch/PKGBUILD`; add its section to `CHANGELOG.md`; write
   the release's text in `docs/release-notes/v<version>.md` (the same headings as
   the others: a sentence, Highlights, New, Improved, Fixed, Downloads, install and
   update notes, checksums); commit.
2. Tag it (`git tag -a v<version> -m "MuseControl <version>"`) and push the tag. The
   `release` workflow checks that the tag matches the version, creates the GitHub
   release with that text, builds on Windows and Linux, and attaches the
   installers, the archives, the source archive and `SHA256SUMS.txt` (run it again
   from the Actions tab with the tag if needed). The `release-notes` workflow, run
   by hand, rewrites the text of existing releases from their files.

## Layout

| Path | Content |
|---|---|
| `app` | desktop application (Slint): window, screens, hi-fi theme |
| `app/translations` | the interface's texts in other languages than French (gettext `.po`) |
| `crates/amp` | receiver-independent interface: capabilities, commands, state |
| `crates/eiscp` | eISCP transport: frames, UDP discovery, TCP connection |
| `crates/music` | music library (tags, covers) and the player: queue, DLNA control, the PC's sound |
| `crates/dlna` | DLNA: finding the receiver's renderer, its control, the built-in HTTP server (files and the live stream) |
| `crates/pcsound` | the PC's sound: capture of what Windows plays (WASAPI loopback), 16-bit stereo |
| `crates/onkyo` | Onkyo module: profile from the receiver's own description (NRI), command encoding, connection kept alive and taken back, simulated TX-RZ50 |
| `tools/rz50` | command-line remote |
| `tools/fake-rz50` | simulated TX-RZ50 on the network |
| `tools/rz50-recon` | phase 0 reconnaissance tool |
| `tools/icon` | renders the icon (`assets/icon/*.svg`) to PNG and .ico |
| `assets/icon` | the icon: SVG sources and their renderings |
| `packaging` | Windows installer (WiX), Linux AppImage and archive, Arch PKGBUILD |
| `.github/workflows` | the checks (each push and pull request); the release builds (on a version tag); release texts |
| `docs/release-notes` | the text of each GitHub release |
| `data/eiscp-commands.yaml` | command catalogue from the 2014 Onkyo documents |

## Application

```sh
cargo run --release -p musecontrol                       # last receiver used, else found on the network
cargo run --release -p musecontrol -- --host 192.168.1.20
```

- Header: link state, zone (main, 2, 3; a lamp on each zone that is on),
  volume (knob: drag or mouse wheel), mute, power. Volume, mute, power and
  input act on the zone selected there.
- Sources: the inputs the selected zone can take, as named on the receiver
  (those hidden in its setup are left out), one click each; the display shows
  the sound and picture arriving on the main zone's input.
- Tuner: FM and DAB, tuning steps (on DAB, the next or previous service), the
  40 preset slots, storing the current station in a slot.
- Listening modes: the modes the incoming sound allows, by family (Dolby and
  DTS upmixers only with their own formats; modes the receiver refused with
  this sound are left out too; "Afficher tous les modes" shows them all), the
  remote's MOVIE/TV, MUSIC, GAME and THX keys, bass and treble.
- Music of the PC: albums of the chosen folders played on the receiver (DLNA),
  play or add from an album's cover, drag albums and tracks into the queue,
  reorder the queue by dragging (or with its ↑ ↓ buttons).
  Under "Musique du PC" in the side menu: Albums, Artistes (compilations under
  "Artistes divers", an album of several artists under each), Genres (genres from
  the tags, `Rock; Pop` in both; Genre | Artiste | Albums when the window is wide)
  and Titres (every track, sorted by any column; Ctrl/Shift+click to select several,
  double-click plays from there, + or drag to the queue). The search filters the
  view shown; letters typed in a list jump to the first matching name ("The" left
  out); the mouse's back and forward buttons (Alt+← →) go through the places seen.
- Son du PC: everything the PC plays (Qobuz, a browser…) sent live to the
  receiver, about 2 s late, switching it to NET; from the music page's transport bar or the
  notification icon's menu. The receiver's volume sets the level. The chevron
  beside the button (or the icon's menu) chooses which output of the PC is sent:
  Windows' default one, followed when it changes, or a given one.
- Réglages: the receiver's settings it lets change over the network (Late Night,
  Music Optimizer, cinema filter, Center Spread, digital filter, A/V sync, centre
  and subwoofer levels, dimmer, sleep timer, HDMI output, sound to the TV, ARC,
  CEC, network standby; the last five after a confirmation), then the
  application's own: receiver address (typed, or found with "Rechercher"), icon
  in the notification area, start minimized, start with Windows, shortcuts,
  music folders, the log. `docs/RECEIVER-SETTINGS.md` lists what the receiver
  exposes and what it does not (Dirac Live, per-channel levels…).
- Windows: an icon in the notification area (show/hide, mute, the PC's sound, quit);
  closing the window hides it. Shortcuts that work in every application:
  Ctrl+Alt+↑ / ↓ for the volume, Ctrl+Alt+M for mute.
- Language: French or English. At first the system's language decides (French
  for a French Windows or `LANG=fr…`, English otherwise); Réglages > Langue
  chooses Automatique, Français or English, applied at once.
- Updates: at start, at most once a day, the application asks GitHub for the latest
  release; when it is newer, a banner offers it (update, notes, later, skip this
  version). Installed with the .msi, the update downloads the new package, checks it
  against the release's `SHA256SUMS.txt`, installs it (same place, for you only or
  for all) and starts the application again; an AppImage is replaced; any other copy
  opens the download page. Without a network nothing shows. Réglages > Mises à jour
  turns the check off or runs it at once.

Settings live in `%APPDATA%\MuseControl\config.toml` (`~/.config/MuseControl/` on Linux;
those of the versions named TX-RZ50 are moved there at the first start):

```toml
host = "192.168.1.20"   # remembered after each connection
tray = true             # false: no icon, closing the window quits
start_minimized = false # true: starts in the notification area
language = "auto"       # "auto" (the system's), "fr" or "en"
pc_sound_output = "{0.0.0.00000000}.{…}"  # output sent by "Son du PC"; left out: Windows' default

[hotkeys]
enabled = true
volume_up = "ctrl+alt+ArrowUp"
volume_down = "ctrl+alt+ArrowDown"
mute = "ctrl+alt+KeyM"
```

Without the receiver: `fake-rz50` then `musecontrol --host 127.0.0.1`. A test copy
started with `MUSECONTROL_INSTANCE=test` runs beside the everyday one, with its own
settings (`MuseControl-test`).

### Translations

The texts are written in French in the code: in the `.slint` files inside
`@tr("…")`, in Rust through `i18n::tr` and `i18n::fill`. Their English is in
`app/translations/en/LC_MESSAGES/musecontrol.po`, built into the program. After
changing texts:

```sh
cargo install slint-tr-extractor
slint-tr-extractor --no-default-translation-context app/ui/*.slint -o app/translations/musecontrol.pot
msgmerge -U app/translations/en/LC_MESSAGES/musecontrol.po app/translations/musecontrol.pot
```

then translate the new entries; a text written in Rust is added to the `.po`
by hand. `cargo test` fails while a text of the Rust side or an entry of the
`.po` has no English. Another language is another folder beside `en`, and a
line in `i18n.rs`.

Every change to the window follows [docs/UI-GUIDELINES.md](docs/UI-GUIDELINES.md):
immediate feedback, one alignment axis per row, the window size is the user's,
screenshots checked at three sizes.

## Command line

```sh
rz50                      # state of the receiver (found on the network, or --host / RZ50_HOST)
rz50 watch [--raw]        # follow the changes (and the protocol messages)
rz50 on | off             # --zone 2 or 3 for the other rooms
rz50 vol 40 | +3 | -3 | up | down
rz50 mute [on|off]
rz50 input [NET|PC|FM...] # lists the inputs when left out
rz50 mode [music|movie|game|thx|"pure direct"...]
rz50 tune 93.3 | up | down
rz50 preset [4|up|down]
rz50 raw MVLQSTN
```

Without the receiver: `fake-rz50` then `rz50 --host 127.0.0.1`.

The TX-RZ50 serves one eISCP client at a time: when another application (the
Onkyo app, Home Assistant) connects, the earlier connection goes silent. The
core notices it and takes the connection back only on the next command.

## Reconnaissance

The PC must be on the same network as the receiver, and the receiver on
(network standby enabled lets it answer in standby too).

```sh
cargo run --release -p rz50-recon -- auto            # discovery, connections, QSTN scan, SSDP, mDNS
cargo run --release -p rz50-recon -- dlna-play song.flac
cargo run --release -p rz50-recon -- dlna-play song.flac --no-length
cargo run --release -p rz50-recon -- dlna-live       # press Enter at each beep
cargo run --release -p rz50-recon -- dlna-live --format l16
cargo run --release -p rz50-recon -- monitor         # what the receiver pushes; type commands
```

`--host <IP>` skips discovery. Results and logs go to `recon-out/`, the
summary to `recon-out/report.md`. On Windows, allow `rz50-recon` in the
firewall the first time: the receiver fetches the music from the PC over HTTP.

## License

MIT or Apache-2.0, at your option. See `THIRD-PARTY-NOTICES.md`.

Onkyo and TX-RZ50 are trademarks of their respective owners. MuseControl is an
independent project, not made, endorsed or supported by Onkyo; the names only say
which receiver it controls.
