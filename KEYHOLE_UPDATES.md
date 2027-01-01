# Updating keyhole-control after a Keyhole update

keyhole-control is a soft fork of the Keyhole dashboard. The engine remains an external
`keyhole-engine` executable; this guide does not assume that engine source is
vendored into keyhole-control. The current TUI parses engine log lines, not Keyhole's
JSON lifecycle stream.

The current catalog supports the exact NemoChonk entries listed by `keyhole-control
list`. Model pulls and verified engine release downloads are implemented, but the Nemo
fitting port covers only part of Keyhole's hardware cases and rig locking is not implemented.
Re-check those boundaries before copying a new Keyhole release into keyhole-control.

Sources: `README.md`, `src/assets.rs`, `src/catalog.rs`, `src/keyhole_control.rs`, `src/fit.rs`, and
`src/inference.rs`.

## Update checklist

1. **Record the Keyhole revision being compared.** Keep the Keyhole checkout
   separate from keyhole-control and inspect a diff between the old and new revisions.
   Do not overwrite the current branch or local work with a Keyhole update.
2. **Read the catalog, launch wrapper, and engine CLI together.** A catalog
   change can require a TOML change, a Rust schema change, or both. A wrapper
   change can require new arguments or environment variables even when the
   model files are unchanged.
3. **Update both catalog copies deliberately.** The repository's `models.toml`
   is compiled into keyhole-control; an existing XDG data-directory copy is not
   overwritten automatically.
4. **Port wrapper behavior, not just file metadata.** Compare model paths,
   warm-up files, optional head/vision files, mode flags, and environment
   defaults.
5. **Check engine compatibility and assets.** Verify the executable, command
   flags, warm-up fixture, model shards, and stop-file protocol before a real
   launch. After a Keyhole release, compare the release archive name, GitHub
   SHA-256 digest, `.sig` asset, and public keys in `app/host/update-key.mjs`;
   `engine download` refuses an unverified or incompatible release.
6. **Review the fitting port separately.** Catalog `fit` values are inputs to
   keyhole-control's Rust calculation; they are not a complete port of Keyhole's
   hardware fitting or locking logic.
7. **Run the Rust tests and inspect a planned launch.** A real `keyhole-control serve`
   needs the external engine and assets and is not a dry-run.

## Files to inspect

| Area | Keyhole sources | keyhole-control sources |
| --- | --- | --- |
| Catalog and download URLs | `app/models/catalog.mjs` (`MODELS`, `FILES`, `KNOWN`, `STARTS`, `url`, `where`) | `models.toml`, `src/catalog.rs` |
| Model download behavior | `app/models/download.mjs` | `src/assets.rs` (`pull_model`, `model_assets`, `download_file`); `src/catalog.rs` supplies pinned URLs and hashes |
| Mode and launch planning | `app/engine/modes.mjs` (`plan`, `q35Vars`, `parkVars`, `served`) and `chat.sh` | `src/keyhole_control.rs`, `src/main.rs` |
| NemoChonk fitting | `app/fit/nemochonk.mjs`, `app/fit/pc.mjs`, and the engine's `engine/src/nemo/ledger.rs`, `room.rs`, and `open.rs` | `src/fit.rs`, `models.toml` |
| Engine flags and serving | `engine/src/cli/serve.rs`, `engine/src/cli/flags.rs` | `src/keyhole_control.rs` |
| Engine release downloads | `app/host/update-install.mjs`, `app/host/update-key.mjs`, `app/release/` | `src/assets.rs` (`engine list`, `engine download`, `engine update`) |
| Stop-file handling | `engine/src/gpu.rs`, `docs/setup.md` | `src/keyhole.rs` |
| TUI log parsing | Engine log output | `src/inference.rs` |

## Catalog migration

Keyhole's catalog is JavaScript data, not keyhole-control's TOML schema. The Rust
catalog types use `deny_unknown_fields`, so do not paste a Keyhole catalog
object directly into `models.toml`; translate the supported fields and omit
unsupported metadata.

| Keyhole catalog value | keyhole-control value | Notes |
| --- | --- | --- |
| `files[].modes[].word` | `models[].id` | One keyhole-control entry per supported exact start. Keyhole-control's current schema has no `modes` array. |
| `files[].id` | `models[].file_id` | Used to map the engine's serving name back to a keyhole-control model id. |
| `files[].folder` | `models[].folder` | Local directory below the models directory. |
| `files[].repo`, `files[].revision` | `models[].repo`, `models[].revision` | Keep the pinned Hugging Face repository and revision together. |
| `files[].shards[].name`, `size`, `sha256` | `models.shards[]` | Preserve every shard; split files must not be collapsed. |
| `files[].shards[].at` | `models.shards[].at` | Transform the path as described below; the two schemas are not identical. |
| `files[].fit.experts` | `models.fit.experts` | NemoChonk fitting metadata. |
| `fit.slot`, `fit.mean`, `fit.fixed`, `fit.vram` | `fit.slot_bytes`, `fit.mean_bytes`, `fit.fixed_bytes`, `fit.vram_experts` | These are renamed and flattened in keyhole-control. |
| `fit.head.experts`, `fit.head.slot`, `fit.head.mean` | `fit.head_experts`, `fit.head_slot_bytes`, `fit.head_mean_bytes` | The drafting-head values are flattened. |
| `fit.sizes` | `fit.sizes` | Keep each pair as `[bytes, layers]`; the second value is a layer count. |
| Model extras with `kind` `head` or `vision` | `models.head` or `models.vision` | Translate the extra's `id`, `folder`, `repo`, `revision`, and `shard`. |

Other Keyhole catalog fields, such as display names, quality scores,
performance measurements, `kind`, `quant`, `checking`, `made`, and `recipe`,
have no direct keyhole-control TOML field. Do not leave them in the TOML unless the Rust
schema is extended; unknown fields are rejected.

### Shard `at` paths need a conversion

Keyhole constructs a download URL as
`https://huggingface.co/REPO/resolve/REVISION/(shard.at ?? shard.name)`.
keyhole-control instead constructs `at + "/" + shard.name`, or just `shard.name` when
`at` is absent (`Keyhole/app/models/catalog.mjs`, `url`; `src/catalog.rs`,
`Shard::repository_path`).

For the current NemoChonk split file, Keyhole has an `at` such as
`UD-Q4_K_XL/<shard name>`. keyhole-control therefore stores `at = "UD-Q4_K_XL"`, not the
full Keyhole path. Root-level shards omit `at`.

If a future Keyhole shard's `at` names a different file from `shard.name`
(for example, a shared n-gram table), keyhole-control's current `at + name` construction
cannot represent it. In that case, update the schema/download logic or leave
the entry unsupported; do not silently strip the path and produce a wrong URL.
Also review `Extra::local_path` if a future head or vision shard has a
repository subdirectory.

### Bundled and XDG catalogs

- `models.toml` at the repository root is embedded with `include_str!` and is
  the bundled catalog.
- On first use, keyhole-control copies that bundled catalog to
  `$XDG_DATA_HOME/keyhole-control/models.toml`, or `~/.local/share/keyhole-control/models.toml`
  when `XDG_DATA_HOME` is unset. `KEYHOLE_CONTROL_DATA` and `KEYHOLE_CONTROL_MODELS_TOML` can
  override the locations.
- An existing copied catalog is never overwritten. After a release update,
  back up and edit/migrate that copy explicitly if you want the new metadata.
- If an entry has no `fit`, `Catalog::load` can fill it from a bundled entry
  with the same `id`, `file_id`, `repo`, and `revision`. Review this fallback
  when changing any of those identity fields.

Sources: `src/catalog.rs` (`BUNDLED_CATALOG`, `Catalog::load`, and
`with_bundled_fit`) and `README.md` (Asset paths and Model catalog).

## Wrapper and environment parity

Compare Keyhole's `plan` in `app/engine/modes.mjs` with
`planned_launch_with_hardware` in `src/keyhole_control.rs`. The current keyhole-control launch is
the NemoChonk path: model plus warm-up, `--ctx`, `--ram-gb`, optional `--head`
and `--vision`, and `--port`. It does not implement every Keyhole family or
mode.

Check each of these when the wrapper changes:

- The first shard is used as the model path; all shards must still exist.
- The Nemo warm-up is `engine/fixtures/nemo-warm-1200.bin` in a Keyhole
  checkout, or keyhole-control's `fixtures/nemo-warm-1200.bin` in its data directory.
  keyhole-control does not generate this fixture.
- Optional head and vision files are passed only when present and when the
  corresponding options are enabled.
- Exact and non-exact modes can require different flags and environment
  variables. keyhole-control currently accepts exact catalog ids, so add explicit
  support rather than assuming a Keyhole `modes` entry will work automatically.
- `KEYHOLE_DRY` is a dry-run switch for Keyhole's `chat.sh`/`refresh.sh`
  launchers: it prints what would run without taking a rig or reading a model.
  It is not a keyhole-control dry-run flag or an engine flag. Check the new launcher
  before using it for comparisons (`Keyhole/docs/setup.md`).

keyhole-control currently sets these wrapper defaults:

| Variable | keyhole-control default | Keyhole reference |
| --- | --- | --- |
| `KEYHOLE_SPARE_GB` | `0.6` | Keyhole scripts/app use `0.6`; the engine alone documents `0.5`. |
| `KEYHOLE_SAMPLING` | `model` | Keyhole scripts/app use `model`; the engine alone documents `request`. |
| `KEYHOLE_PARK` | `2` | Keyhole's exact-mode wrapper sets `2` where parking is allowed; the engine alone does not enable it. |
| `KEYHOLE_READ16` | `1` | Keyhole's app/CLI faster-reading setting; the engine alone documents it as off. |

Use `--park N` or the optional `park` key in `config.toml` to override the built-in value. The CLI takes
precedence over `KEYHOLE_PARK`, which takes precedence over the config file.

These are keyhole-control's choices, not universal engine defaults. Re-read
`Keyhole/app/engine/modes.mjs`, `Keyhole/chat.sh`, and
`Keyhole/docs/setup.md` after an update instead of assuming the engine kept
the same defaults.

## Engine, fixtures, and process control

- `KEYHOLE_CONTROL_ENGINE`/`KEYHOLE_ENGINE` overrides the executable. A Keyhole root can
  instead provide `engine/target/release/keyhole-engine`; otherwise keyhole-control uses
  `bin/keyhole-engine` below its data directory. Verify that the selected
  executable exists and supports the flags keyhole-control passes.
- `KEYHOLE_CONTROL_WARM`/`KEYHOLE_WARM` overrides the warm-up path. Check that the new
  Keyhole release still provides a compatible Nemo fixture. `engine download` installs the
  release's `engine/fixtures` files below the data directory; it does not generate a fixture.
- `validate_launch` checks model shards and the warm-up file, and checks
  path-like engine executables, but it does not prove engine/model
  compatibility. Use `pull MODEL` and `engine download` for missing assets; `serve`
  still reports an error instead of fetching them implicitly.
- keyhole-control creates a per-process stop file below `run/` and passes its path as
  `KEYHOLE_STOP`. The engine monitors that file; keyhole-control also has signal
  cleanup if the process does not exit. If the engine changes this protocol,
  review both `src/keyhole.rs` and the engine's GPU stop handling.

Sources: `src/keyhole_control.rs` (`Paths`, `planned_launch_with_hardware`, and
`validate_launch`), `src/keyhole.rs`, `Keyhole/engine/src/cli/serve.rs`,
`Keyhole/engine/src/gpu.rs`, and `Keyhole/docs/setup.md`.

## Fitting and log parsing

The values in `models.toml` feed `src/fit.rs`, but that file explicitly covers
a fresh launch with a discrete GPU or the RAM-only case. It does not include
all previous-load, integrated-GPU, or rig-locking behavior from Keyhole. When
`app/fit/nemochonk.mjs`, `app/fit/pc.mjs`, or the engine's Nemo fitting code
changes, compare the formulas and constants and add Rust tests for the affected
hardware cases. Do not treat a TOML-only update as a complete fitting update.

If engine log lines change, update the regular expressions and tests in
`src/inference.rs`. The current TUI depends on those text lines; a new JSON
engine interface would be a separate parser/integration task.

Sources: `src/fit.rs`, `src/inference.rs`, `Keyhole/app/fit/nemochonk.mjs`,
`Keyhole/app/fit/pc.mjs`, and `Keyhole/engine/src/nemo/`.

## Downloads and release updates

- `keyhole-control pull MODEL` reads the copied `models.toml`, downloads every main shard plus any
  configured head/vision shard from its pinned Hugging Face URL, and verifies each file's SHA-256.
  A failed or interrupted download leaves a `.part` file for a later resumed attempt; a hash mismatch
  removes that partial file. Updating a model therefore requires updating both the bundled catalog
  and the user's copied `models.toml` deliberately.
- `keyhole-control engine list` shows the latest non-draft, non-prerelease GitHub releases (up to ten)
  and marks the version recorded in `engine.toml`. `engine download [VERSION]` installs the requested
  recent release (with or without a leading `v`), or the latest release when VERSION is omitted.
  `engine update` requires existing
  `engine.toml` metadata and installs the latest release.
- Engine installation currently supports Linux and Windows. It requires a platform archive with a
  GitHub SHA-256 digest and a separate `ARCHIVE.sig` asset. The signature is checked against the
  Ed25519 public keys vendored from Keyhole's `app/host/update-key.mjs`; the archive is then staged
  and only `bin/keyhole-engine[.exe]` and `engine/fixtures/*` are installed, with fixtures mapped to
  the data directory's `fixtures/` directory. Other archive contents are ignored. If Keyhole changes
  its release naming, signing text, keys, archive layout, or fixture
  names, update `src/assets.rs` and its tests rather than bypassing verification.
- Downloads use the data directory, not a Keyhole checkout. Custom `KEYHOLE_CONTROL_ENGINE` and
  `KEYHOLE_CONTROL_WARM` overrides are not rewritten by an engine update; review them after updating.

## Validation after an update

Run the Rust tests (offline when dependencies are already cached):

```bash
cargo test --offline
```

Then check `keyhole-control list`. The launch planner is covered by the Rust tests;
keyhole-control does not currently expose a dry-run `serve` command. Before a real
`keyhole-control serve`, confirm that the engine executable, every model shard, the
warm-up fixture, and any selected head/vision files are present. If the update
changes the catalog schema, mode behavior, engine CLI, fitting algorithm, or
log format, update the corresponding Rust code and tests as well as the TOML.
