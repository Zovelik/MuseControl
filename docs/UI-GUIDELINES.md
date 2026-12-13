# UI guidelines

The app is a finished product, not a prototype. These rules apply to every screen and
every change; a change that breaks one is not done.

## 1. Optimistic UI: react at once, confirm later

- Every user action updates the window **immediately**, locally: the selected item, the
  track, the value, the state of the button. No control waits for a round trip to the
  receiver or the renderer before it reacts.
- Until the device confirms, the control that was used shows a **pending** state
  (pulsing LED, spinner on the button, dimmed value).
- A confirmation never overwrites a **newer** local intent (for example the volume is
  still being dragged, or a second track was chosen meanwhile).
- On refusal or timeout the control goes back to what the device reports, with a short
  notice in the status line saying why.
- Implementation: the pure logic lives in `app/src/intent.rs` (and `Queue` in the music
  crate), is unit-tested, and the window shows `intent ⊕ device state`.

## 2. Layout

- One vertical rhythm on a 4 px grid; paddings, gaps and radii come from `Theme`.
- Every row of controls is centred on **one vertical axis**: the header (title, link,
  zone buttons, knob, volume readout, mute, power), the transport bar (cover, title
  block, previous/play/next, position slider and times), toolbars and list rows.
  Centre with the layout (`alignment`, fixed heights), never with hand-computed `y`.
- Text never changes the size of its container: fixed or flexible widths with `elide`.
  A longer title, a notice or an error appearing must not move other controls.
- The window is drawn by Slint's software renderer (chosen in `main`). The GPU renderer
  (femtovg) sometimes showed letters from its glyph cache corrupted, as in "NET" with a
  broken N. Check text in the screenshots letter by letter at 2x or more.
- One font per row of text: the display font (Share Tech Mono) has its own line box and
  sits higher or lower than Barlow at the same size. It is for the VFD displays and
  readouts only; list rows (numbers, titles, durations) use the interface font, so
  everything in the row shares one centre.
- Symbols (play, pause, arrows, plus, close, note) are drawn paths from `Icons`, never
  characters: the interface fonts lack most of them, and the fallback font a system picks
  has other metrics. Run the glyph check in the self-check when adding text symbols.
- Metadata (titles, artists, albums, folder names) is shown in Barlow, which covers the
  Latin scripts (Vietnamese included); Greek, Cyrillic and others fall back to the system
  font. Never show metadata in the display font, which covers Western Latin only.
- Pressing and moving is for dragging items: scrolling areas scroll with the wheel and
  never pan with the mouse (`mouse-drag-pan-enabled: false`).
- No hover flicker: an element shown on hover (buttons on a cover, row actions) is part
  of the hover state it depends on. The card's hover includes the hover of its own
  buttons, and the buttons live inside the card's `TouchArea`, so moving onto them never
  hides them. Prefer fading (`opacity`) to adding and removing elements, so nothing moves.
- Panels that belong to the window (the music player, the play queue) sit flush with the
  window's edges: no outer margin, square corners, a 1 px line to set them apart.

## 3. The window belongs to the user

- Content never resizes the window. Only `min-width` / `min-height` on the window,
  never a maximum, never a preferred size that follows the content after start-up.
- A `Flickable` takes its content's size limits (minimum, preferred **and maximum**)
  unless it sets its own: every scrolling area sets all six (`min-*`, `preferred-*`,
  `max-*`), so lists and pages never reach the window. A short list must not cap the
  area's height, a narrow one must not cap the page's width.
- Text never sets a width: labels in rows that span the window (header, status line,
  transport bar) have a fixed width or stretch, and elide. A long track title, input
  name or notice must not raise the window's minimum width.
- Resizing works from every edge and corner, down to the minimum size; pages scroll
  inside the area between the header and the status line.
- The app logs `## content minimum WxH` in `%TEMP%\musecontrol.log` whenever the
  content's minimum size changes: after start-up it must stay the same whatever is
  shown.

## 4. Self-check before delivering

- Screenshots at **1080×600**, **1280×860** and **1920×1080** of every screen and state
  touched: idle, playing, pending, standby, long titles, empty lists, and the window
  **maximized** and **restored after maximize**.
- Inspect the alignment at 2× zoom on each row listed in rule 2; fix, then deliver.
- Resize the window by dragging (not only programmatically, which bypasses the
  minimum and maximum sizes) and check it can shrink and grow.
- Pointer behaviour (hover, drag and drop) is checked by `app/src/ui_tests.rs`, which
  drives the window with Slint's testing backend; extend it when adding such behaviour.
- The delivery note lists the screenshots that were checked.
