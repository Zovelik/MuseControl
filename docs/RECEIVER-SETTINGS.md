# What the TX-RZ50 exposes over eISCP (settings)

Read-only inventory of the TX-RZ50 (firmware R126-0711-0170-0031-0000), made on
13 December 2026 by sending `xxxQSTN` queries on port 60128. It complements the
164-command scan of `recon-out/scan.md` (12 December), which went through every
command of `data/eiscp-commands.yaml`. Only two writes were tried, each undone at once:
`SWLUP`/`SWLDOWN` and `AVSUP`/`AVSDOWN`.

## Settings the receiver answers to

| Code | Setting | Answer seen | Values (eISCP) | In the app |
|---|---|---|---|---|
| `DIM` | Front display dimmer | `00` | `00` bright, `01` dim, `02` dark (`03` off, `08` bright with LED off, on some models) | Affichage |
| `SLP` | Sleep timer | `OFF` | `OFF`, `01`..`5A` minutes (hex) | Minuterie |
| `LTN` | Late Night (Dolby dynamic range) | `00` | `00` off, `01` low, `02` high, `03` auto (TrueHD) | Son |
| `MOT` | Music Optimizer (compressed sources) | `00` / `01` | `00` off, `01` on | Son |
| `RAS` | Cinema filter (Re-EQ) | `00` | `00` off, `01` on | Son |
| `CTS` | Center Spread (Dolby Surround) | `00` | `00` off, `01` on | Son |
| `DGF` | Digital filter of the DACs | `03` | `00` slow, `01` sharp, `02` short; `03` is not in the public list (taken for the receiver's automatic choice) | Son |
| `AVS` | A/V sync (audio delay) | `0000` | `+005`, `+010`… in 5 ms steps (UP/DOWN step by 5 ms) | Son |
| `DLC` / `DCE` | Dialogue control (DTS:X) | `00` / `00` | `DLC` 0..6 dB; `DCE` says whether it applies to the current sound | Son (only when `DCE01`) |
| `SWL` | Subwoofer level (temporary) | `000` | half-dB steps; `UP`/`DOWN` answered `N/A` in Stereo with no subwoofer playing | Niveaux |
| `CTL` | Centre level (temporary) | `000` | as `SWL`; `UP`/`DOWN` answered `N/A` in Stereo | Niveaux |
| `CEC` | HDMI CEC | `01` | `00` off, `01` on | HDMI (confirmation) |
| `ARC` | HDMI audio return channel | `01` | `00` off, `01` auto | HDMI (confirmation) |
| `HAO` | Sound also sent to the TV over HDMI | `02` | `00` off, `01` on, `02` auto | HDMI (confirmation) |
| `HDO` | HDMI output used | `01` | `00` none, `01` main, `02` sub, `03` both… | HDMI (confirmation) |
| `NSB` | Network standby | `ON` | `ON`, `OFF` (off: the app can no longer wake the receiver) | HDMI & réseau (confirmation) |

Also answered, but read-only information or not a user setting: `SPI` speaker layout
(`0200000---000`), `HOI` HDMI output information, `SLA` audio selector (`05`), `TGA` 12 V
trigger, `DIF` display mode, `TPD` temperature, `FWV` firmware, `AEQ`/`EQS`/`STW`
(AccuEQ settings of older models; all `00` here, where the room correction is Dirac
Live: left out of the app, their meaning on this model is not known). `ECO` answers `N/A`.

## Settings the receiver does not expose

These stay silent (the receiver ignores codes it does not have):

- **Dirac Live** (filter on/off, slot choice) and any room correction: no answer to `ADY`,
  `ADQ`, `ADV`, `DRC`, `DRL`, `DRF`, `DRA`, `DRV`, `DRS`, `DRM`, `DIR`, `DIL`, `RCF`, `RCO`,
  `RCM`, `ACR`, `ROC`, `RMC`, `RMS`, `ACM`, `FLT`, `FIL`.
- **Dynamic volume / volume leveller**: `DVL`, `DYV`, `DYN`, `LLV`, `VLV`.
- **Per-channel levels** other than centre and subwoofer: `TCL`, `TFL`, `TFW`, `TFH`, `TSR`,
  `TSB`, `TSW`, `SBL`, `SLR`, `SW2` (second subwoofer).
- **Speaker layout / A-B**: `SPA`, `SPB`, `SPL`, `SPS`, `SPK`, `SPC`, `SPM`.
- **Phase Matching Bass** `PMB`, **LFE level** `LFE`, **IMAX Enhanced** `IMX`/`IMA`,
  **auto standby** `ASB`/`APD`, **upsampling** `UPS`, **Dolby/DTS loudness** `DLV`, `ADS`.

They are only reachable from the receiver's own setup menu (on the TV) or the Onkyo
Controller app.
