# keyhole-control

`keyhole-control` is a wrapper for [`keyhole-engine`](https://github.com/iTroy0/Keyhole/tree/main/engine)
that downloads models and fixtures, builds engine command line args, runs it and shows engine and system
information in a terminal interface.

Used as a local inference experiment, use at your own risk.

See [KEYHOLE_UPDATES.md](KEYHOLE_UPDATES.md) for the checklist to follow when
Keyhole changes its catalog, engine, wrapper, or fitting logic.

![Keyhole TUI dashboard](tui-screenshot.png)

## Installation

```bash
cargo install --git https://github.com/niclashoyer/keyhole-control.git
```

## Usage

```bash
keyhole-control engine list
keyhole-control engine download v0.1.35
keyhole-control engine update
keyhole-control list
keyhole-control pull nemochonk-gsq-iq3s
keyhole-control serve nemochonk-gsq-iq3s --ctx 128k --port 9090
```

The model ids currently supported are the exact NemoChonk variants shown by `keyhole-control list`:
`nemochonk-q4kxl`, `nemochonk-gsq-iq3xxs`, `nemochonk-gsq-iq3s`, `nemochonk-gsq-iq2s`,
`nemochonk-gsq-iq2xs`, and `nemochonk-gsq-iq2xxs`.

The engine, model shards, and Nemo warm-up fixture must be present before `serve`. If required assets
are missing, `serve` lists all missing items and the corresponding `pull` / `engine download` commands.
On an interactive terminal, it can offer to run those downloads after explicit confirmation; otherwise
it exits without downloading. Use `keyhole-control pull MODEL` to download the model shards and optional
head/vision assets recorded in `models.toml`. Downloads use the pinned Hugging Face repository and
revision, resume partial `.part` files, and verify SHA-256 before moving them into place. Model pulls
print periodic byte and percentage progress during active downloads.

Use `keyhole-control engine list` to list recent Keyhole releases, `keyhole-control engine download
[VERSION]` to install a release (the latest one if VERSION is omitted), and `keyhole-control engine
update` to install the latest release. Engine downloads currently support Linux and Windows. They
verify GitHub's SHA-256 digest and Keyhole's Ed25519 release signature before extracting only the
engine executable and `engine/fixtures` files into the keyhole-control data directory. Hardware
fitting is partial, and rig locking is not implemented yet; missing assets produce an explicit error.

### API and LAN connection

`--port PORT` sets the engine port and `--ctx N|NK|NM|NG` sets its context size. LAN is disabled
by default. `--lan` enables listening on all local addresses; it reuses
`--api-key KEY` or `KEYHOLE_LAN_KEY`, then the `lan_key` in `config.toml`, and otherwise generates
and stores a 32-character API key. For compatibility, `--api-key KEY` by itself also enables LAN.
Keys need at least 16 ASCII graphic characters, and explicit or environment keys are not saved.

`--lan-filter ADDRS` sets `KEYHOLE_LAN_AT`, a comma-separated list of this machine's IPv4 or IPv6
addresses that LAN clients may use. It is a destination filter, not a bind address, and is only
used when LAN is enabled; `0.0.0.0` and `::` are rejected. With no filter, all local addresses are
allowed. `KEYHOLE_LAN_AT` and `KEYHOLE_LAN_KEY` are also honored; an environment key enables LAN,
while a filter or stored key alone does not.

### Configuration

`config.toml` is stored next to `models.toml` in the keyhole-control data directory. Set `KEYHOLE_CONTROL_CONFIG` to
use a different path. It supports an automatically maintained `lan_key` plus optional `port`, `context`,
`faster_reading`, and `park` defaults:

```toml
port = 9090
context = "128k"
park = 2
```

`context` accepts either a byte count or a string with a `K`, `M`, or `G` suffix. `park` accepts an
integer or string and is passed to the engine as `KEYHOLE_PARK` (`0` disables parking). For `port`,
`context`, and `park`, precedence is CLI options, then `KEYHOLE_PORT`/`KEYHOLE_CTX`/`KEYHOLE_PARK`,
then config defaults, then built-in defaults. Other TOML keys are preserved when keyhole-control saves
a generated LAN key. On Unix, the file is written with user-only permissions.

## Asset paths

By default, keyhole-control uses `$XDG_DATA_HOME/keyhole-control`. When `XDG_DATA_HOME` is unset,
this resolves to `~/.local/share/keyhole-control/`:

```text
~/.local/share/keyhole-control/
├── models/              # downloaded model shards and optional assets
├── bin/                 # keyhole-engine executable
├── fixtures/            # engine warm-up fixtures
├── engine.toml          # installed engine release metadata
├── .downloads/          # resumable model/engine downloads
├── models.toml          # editable model metadata
├── config.toml          # defaults and persisted LAN key
├── logs/                # combined stdout/stderr for each engine run
├── crashes/             # per-crash folders with report.md and engine.log
└── run/                 # per-process KEYHOLE_STOP files
```

Set `KEYHOLE_CONTROL_DATA` to choose the data directory directly, or override individual paths with
`KEYHOLE_CONTROL_MODELS`, `KEYHOLE_CONTROL_ENGINE`, and `KEYHOLE_CONTROL_WARM`. `KEYHOLE_CONTROL_ROOT` or `KEYHOLE_ROOT` can point at a
Keyhole checkout; its `models`, `engine/target/release/keyhole-engine`, and
`engine/fixtures/nemo-warm-1200.bin` are used as defaults. Downloads install into the data directory;
if you use one of the executable or warm-up overrides, check that it still points at the intended
files after an engine update. `engine.toml` records the installed release version, executable name,
archive SHA-256, and release URL.

### Model catalog

`models.toml` contains the model-specific metadata used by `list` and `serve`. On first use,
keyhole-control copies the bundled catalog to `models.toml` in the data directory; an existing file is never
overwritten. Set `KEYHOLE_CONTROL_MODELS_TOML` to use a different catalog path.

Each `[[models]]` entry defines `id`, `file_id`, `folder`, `repo`, `revision`, and one or more
`[[models.shards]]` entries with `name`, `size`, and `sha256`. A shard may also have an optional `at`
repository directory. Optional inline `head` and `vision` entries describe extra GGUF files passed to
the engine. Edit the copied file to add or change models without rebuilding keyhole-control; malformed TOML
and invalid entries are reported as errors. `pull MODEL` uses these entries directly; it does not query
Keyhole for additional model metadata.

Run `keyhole-control --help` for the complete command and control summary.
