# TX-RZ50

A native remote control for the Onkyo TX-RZ50 receiver, for Windows and Linux:
every function of the receiver over the network (eISCP), and your own music
(MP3, WAV, FLAC) played on it from the PC.

Rust, with a [Slint](https://slint.dev) user interface (coming).

## Status

Phase 1: the core and the TX-RZ50 module, driven from the command line.
Phase 0 (reconnaissance of the real receiver with `rz50-recon`) is done.

## Layout

| Path | Content |
|---|---|
| `crates/amp` | receiver-independent interface: capabilities, commands, state |
| `crates/eiscp` | eISCP transport: frames, UDP discovery, TCP connection |
| `crates/onkyo` | Onkyo module: profile from the receiver's own description (NRI), command encoding, connection kept alive and taken back, simulated TX-RZ50 |
| `tools/rz50` | command-line remote |
| `tools/fake-rz50` | simulated TX-RZ50 on the network |
| `tools/rz50-recon` | phase 0 reconnaissance tool |
| `data/eiscp-commands.yaml` | command catalogue from the 2014 Onkyo documents |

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
