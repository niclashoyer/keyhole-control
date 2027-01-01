# keypin

`keypin` is a soft fork of the [Keyhole project](https://github.com/iTroy0/Keyhole) dashboard.
It builds one Rust executable that starts the external `keyhole-engine` and shows the existing TUI.
The TUI parses engine log lines and typed process events; it does not depend on `keyhole-cli` or its
JSON lifecycle stream.

Used as a local inference experiment, use at your own risk.

![Keyhole TUI dashboard](tui-screenshot.png)

## Installation

```bash
cargo install --path .
```

## Usage

```bash
keypin list
keypin serve nemochonk-gsq-iq2xxs
keypin serve nemochonk-gsq-iq2xxs --headless
```

The model ids currently supported are the exact NemoChonk variants shown by `keypin list`:
`nemochonk-q4kxl`, `nemochonk-gsq-iq3xxs`, `nemochonk-gsq-iq3s`, `nemochonk-gsq-iq2s`,
`nemochonk-gsq-iq2xs`, and `nemochonk-gsq-iq2xxs`.

`keypin serve` starts `keyhole-engine serve` directly. `--headless` runs the same supervisor and
prints engine logs to stderr instead of opening the TUI. `q` or Ctrl-C requests a stop through the
engine's `KEYHOLE_STOP` file, with signal cleanup if the engine does not exit.

The engine, model shards, and Nemo warm-up fixture must already exist. Model downloads, hardware
fitting, and rig locking are not implemented yet; missing assets produce an explicit error.

## Asset paths

By default, keypin uses `$XDG_DATA_HOME/keypin`, or `~/.local/share/keypin` when `XDG_DATA_HOME` is
unset:

```text
~/.local/share/keypin/
├── models/
├── bin/keyhole-engine
├── fixtures/nemo-warm-1200.bin
├── models.toml          # editable model metadata
└── run/                 # per-process KEYHOLE_STOP files
```

Set `KEYPIN_DATA` to choose the data directory directly, or override individual paths with
`KEYPIN_MODELS`, `KEYPIN_ENGINE`, and `KEYPIN_WARM`. `KEYPIN_ROOT` or `KEYHOLE_ROOT` can point at a
Keyhole checkout; its `models`, `engine/target/release/keyhole-engine`, and
`engine/fixtures/nemo-warm-1200.bin` are used as defaults.

### Model catalog

`models.toml` contains the model-specific metadata used by `list` and `serve`. On first use,
keypin copies the bundled catalog to `models.toml` in the data directory; an existing file is never
overwritten. Set `KEYPIN_MODELS_TOML` to use a different catalog path.

Each `[[models]]` entry defines `id`, `file_id`, `folder`, `repo`, `revision`, and one or more
`[[models.shards]]` entries with `name`, `size`, and `sha256`. A shard may also have an optional `at`
repository directory. Optional inline `head` and `vision` entries describe extra GGUF files passed to
the engine. Edit the copied file to add or change models without rebuilding keypin; malformed TOML
and invalid entries are reported as errors.

Run `keypin --help` for the complete command and control summary.
