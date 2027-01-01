# TODO: Other models

Planned work for adding upstream Keyhole models such as Muse Glimmer, Qwen4, and
Flash-Next. The current catalog, launch planner, fitting code, and log parser are
primarily NemoChonk-specific. The Hugging Face downloader itself is mostly reusable.

## Recommended implementation order

- [ ] **Generalize the model catalog schema**
  - Add a model family/kind and per-family launch defaults, context limits, and
    warm-up fixture metadata.
  - Replace or extend the Nemo-only fitting metadata with family-specific dense and
    MoE fitting data.
  - Represent shared head/vision assets without duplicating them in every model entry.
  - Remember that the Rust catalog currently rejects unknown TOML fields.

- [ ] **Add family-specific launch profiles**
  - Branch launch planning by family instead of always emitting the NemoChonk command.
  - Muse Glimmer: omit the warm-up argument and `--ram-gb`; use its dense-model behavior.
  - Qwen4 and Flash-Next: select the appropriate warm-up fixture and RAM defaults, and
    add the required family-specific flags and environment variables.
  - Update missing-asset validation so Glimmer does not require a warm-up fixture.
  - Keep `KEYHOLE_CONTROL_WARM`/`KEYHOLE_WARM` overrides deliberate when warm-up paths
    become family-specific.

- [ ] **Fix download paths and shared shards**
  - Support a shard's full remote path. Upstream `shard.at` can name a different file,
    such as a shared n-gram table or an `MTP/...` head; `at + "/" + name` is not enough.
  - Check local paths for extras stored in repository subdirectories.
  - Hard-link or otherwise deduplicate shared shards so quantizations do not download
    the same bytes repeatedly.

- [ ] **Port family-specific fitting and log parsing**
  - Add dense fitting for Glimmer and the appropriate MoE fitting data for Qwen4 and
    Flash-Next if hardware fitting is exposed for those models.
  - Add engine log patterns for each family; the current TUI expressions are Nemo-specific.
  - Add launch-planning and parser tests for each new family.

## Suggested rollout

1. Generalize the catalog and download path handling first.
2. Add Glimmer support, since its launch path is the simplest.
3. Add Qwen4 and Flash-Next launch profiles and assets.
4. Port fitting and TUI log parsing as needed for each family.

Do not port the entire Node.js wrapper. Only add the model-family behavior required by
keyhole-control, and consult [KEYHOLE_UPDATES.md](KEYHOLE_UPDATES.md) when upstream
Keyhole changes its catalog, engine, wrapper, or fitting logic.
