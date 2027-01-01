A TUI dashboard for the [Keyhole project](https://github.com/iTroy0/Keyhole). It reads
`keyhole-cli serve --json` lifecycle events for the engine state and model, and parses the engine's
stderr log for detailed inference stats. It also provides system resource information like GPU/CPU
and RAM usage.

Used as a local inference vibe coded test, use at your own risk.

![Keyhole TUI dashboard](tui-screenshot.png)

## Installation

```bash
cargo install --git https://github.com/niclashoyer/keyhole-dashboard
```

## Example usage

```bash
keyhole-dashboard --keyhole ~/path/to/Keyhole-0.1.33/keyhole-cli --context 128k -- serve --faster-reading --ctx 128k nemochonk-gsq-iq3s
```

The arguments after `--` are passed to Keyhole, with `--json` added automatically. Run
`keyhole-dashboard --help` for the complete list of options and controls.
