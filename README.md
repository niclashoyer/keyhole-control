A TUI dashboard for the [Keyhole project](https://github.com/iTroy0/Keyhole).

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

The arguments after `--` are passed to Keyhole. Run `keyhole-dashboard --help` for the complete list of options and controls.
