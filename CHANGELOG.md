# Changelog

## 0.3.2 (2026-12-15)

- Réglages: one click opens a drop-down list; the first click on each list only
  selected it, the list opened at the second.

## 0.3.1 (2026-12-14)

- Windows installer: the Start menu and desktop shortcuts show the application's
  icon again (it was blank).

## 0.3.0 (2026-12-14)

- Réglages: the settings with several values are drop-down lists (mouse or
  keyboard), every control the same width on one edge; in a wide window the two
  columns are exactly as wide as each other.
- Header: the mute button as far from the volume as from the power button.
- Updates: a newer release on GitHub is offered at start (once a day at most) in a
  banner; installed with the .msi or as an AppImage, MuseControl downloads it, checks
  its SHA-256, installs it and starts again; otherwise the download page opens.
  Réglages > Mises à jour: the check at start on or off, and "Vérifier" now.
  Offline or with GitHub out of reach, nothing shows and nothing waits.
- A site: <https://zovelik.github.io/MuseControl/>, from the `gh-pages` branch.

## 0.2.0 (2026-12-13)

- English interface: French or English, chosen from the system's language at the
  first start, then in Réglages > Langue (applied at once).
- Music: a double click plays a track (album, track list, queue); a right click
  opens a menu (play now, play next, add to the queue, go to the album or the
  artist, show in the file explorer; in the queue: play, remove, move to the top
  or the end).
- Header: the zones centred in the window, the volume readout aligned.
- "Afficher dans l'Explorateur" opens the track's folder with the chosen tracks
  selected; it opened the Documents folder for any path with a space.
- Tuner: the FM dial can be dragged (and the arrow keys step); on DAB the display
  shows "RECHERCHE" while the receiver looks for the next service.

## 0.1.0 (2026-12-13)

First release of MuseControl, a desktop remote for the Onkyo TX-RZ50 receiver,
for Windows and Linux.

- Receiver: power, volume (knob, mouse wheel, keyboard and global shortcuts),
  mute; zones 2 and 3 with their own power, volume and input.
- Tuner: FM and DAB, presets, tuning and the station's name.
- Sources: every input of the receiver, with what comes in (audio format,
  channels, video).
- Listening modes: the modes the incoming sound allows, the remote's mode keys,
  bass and treble.
- Réglages: the receiver's settings it lets change over the network (Late Night,
  dimmer, A/V sync, dialogue and levels, HDMI and network options), and the
  application's own (notification icon, start with Windows, shortcuts, receiver
  address).
- Music of the PC: MP3, FLAC and WAV from chosen folders played on the receiver
  over DLNA; browse by album, artist, genre or every track; search; a queue to
  fill by click or drag and drop.
- Son du PC: everything the PC plays sent live to the receiver.
- Windows installer (.msi) and portable .zip; Linux AppImage, archive and Arch
  PKGBUILD.
