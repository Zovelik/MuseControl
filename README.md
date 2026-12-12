# TX-RZ50

A native remote control for the Onkyo TX-RZ50 receiver, for Windows and Linux:
every function of the receiver over the network (eISCP), and your own music
(MP3, WAV, FLAC) played on it from the PC.

Rust, with a [Slint](https://slint.dev) user interface (coming).

## Status

Phase 0: reconnaissance of the real receiver. `rz50-recon` is a throwaway
command-line tool that answers the open questions before the core and the
interface are written: which eISCP commands the TX-RZ50 answers, whether its
DLNA renderer plays FLAC, MP3 and WAV from the PC, whether it accepts a live
stream, and with what latency.

## Layout

| Path | Content |
|---|---|
| `crates/eiscp` | eISCP transport: frames, UDP discovery, TCP connection |
| `tools/rz50-recon` | phase 0 reconnaissance tool |
| `data/eiscp-commands.yaml` | command catalogue from the 2014 Onkyo documents |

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
