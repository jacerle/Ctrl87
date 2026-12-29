# Agent instructions – CTRL87 open firmware

Goal: open-source firmware for the Focus Lab **CTRL87** keyboard (sold by Swagkeys), built on
[RMK](https://github.com/rmk-rs/rmk), and possibly upstreamed later.

## Conversation and language

- Reply to the user in **English** (the user may write in Norwegian).
- Write everything in the repo (docs, code, comments, commits) in **English**, so it can be upstreamed.

## User approvals and `sudo`

- Ask the user for explicit approval (using the harness's interactive prompt tool when available) before any device
  action ("Hard safety rules") and for choices with real trade-offs.
- The agent cannot enter the `sudo` password: ask the user to run `sudo` commands (`insmod`, `usbreset`, `systemctl`,
  etc.) and report the output.

## Hard safety rules

The keyboard is the user's daily driver, and recovery paths are not yet proven.

- **Never send anything to the keyboard** (HID output/feature reports, vendor commands,
  firmware) without the user's explicit approval *for that specific action*. Read-only probing
  of what the OS already exposes (sysfs/PnP descriptors) is fine.
- Before any flashing experiment, [docs/safety.md](docs/safety.md) must show a verified way
  back to the original firmware. Update it when you learn something new.
- The USB-C connection on the keyboard can drop out (observed 2026-10-31). Ask the user to
  secure the cable before any write operation.
- Battery: 8000 mAh Li-ion. Ask the user to turn off the power switch before opening the case.

## Copyright / what may be committed

- **Do not commit vendor binaries, the vendor web-driver JavaScript, or large excerpts of
  decompiled vendor code.** Commit our own findings in our own words, addresses, register
  offsets, and protocol descriptions, plus our own scripts.
- Vendor files are downloaded into `work/` (git-ignored) by `tools/fetch-vendor-firmware.sh` (SHA-256 checked).

## Repo layout

- `docs/` – everything we have learned. Start with [docs/README.md](docs/README.md).
- `firmware/` – open-source firmware (`firmware/src/`: `srf.rs`, `afh.rs`, `assets.rs`, `app/link.rs`, `app/dotmatrix.rs`,
  `bin/rmk/main.rs`). **Active target is M4 (RMK)**; use `CTRL87_DIAG_FEATURES=none CTRL87_EMU_GROUPS=none tools/build-firmware.sh rmk` (~12 s,
  host unit tests + release build + XIP/manifest checks; full-feature + `diag-logs` exceeds Bank A XIP).
  To fit `diag-logs` and Unicorn tests, disable a feature with `CTRL87_DISABLE_FEATURES=spectrum` (valid: `ble,radio,display,backlight,spectrum`),
  then run `CTRL87_EMU_GROUPS=smoke` (~25 s) or full `tools/build-firmware.sh rmk` (~5–6 min, pass timeout ≥ 600 s; `CTRL87_SKIP_BUILD=1` reuses the last build).
  Rust runs in a container via `tools/rust-env.sh <cmd>` (not on host `PATH`; defaults `CARGO_TARGET_DIR` to `/tmp/ctrl87-firmware-target-$UID` on `tmpfs`).
  Bank A XIP is near its `0x1306E000` ceiling: prefer small `const` tables and single `outln!` sites over extra format/division code (see `docs/firmware-plan.md`). Do not
  build or update M3 (`ctrl87-m3`) unless explicitly requested.
- **RMK BLE GATT:** Edit `work/rmk-0.9.0/` and run `tools/update-rmk-patch.sh` to update `firmware/patches/rmk-0.9.0.patch`. Append new services at the end of `ble_server::Server` (preserves bonded hosts' cached GATT handles) and route notifications through `ble_server::notify_bytes` to avoid per-length `Characteristic::notify` XIP monomorphization bloat.
- `tools/` – scripts for flashing (`xloader.py`, `c87-console.py loader`), vendor fetch, and Ghidra →
  [tools/README.md](tools/README.md). Live read-only diagnostics on `ctrl87-rmk`: `tools/c87-console.py info` and
  `tools/radio-session.py --drain` (drains buffered wireless log and prints per-stretch summary).
- `work/` – git-ignored scratch: decompiled vendor C/asm (`work/out/`), Ghidra projects, and host tooling →
  [docs/work-files.md](docs/work-files.md). Host Python is stdlib-only (`work/venv` holds pinned `unicorn` from
  `tools/requirements-emu.txt`).
- **Companion app (`ctrl87-companion`, local checkout `../../ctrl87-companion`, read its `AGENTS.md` first):** changing CDC-ACM console output, Bank B
  Asset Partition, or release manifest? Update `crates/ctrl87-core/src/config.rs`, `crates/ctrl87-gtk/src/{logic.rs,config_view.rs}`, and
  `android/app/src/main/java/io/github/jacerle/ctrl87/{protocol,ui}/`, then verify with `./scripts/check.sh` and `./scripts/screenshot.sh`.

## Documentation rules

- Separate **confirmed** facts from **hypotheses**. Write how something was confirmed
  (which address/function/string), so others can check it.
- Add new findings to the relevant doc, and add a dated entry to [docs/analysis-log.md](docs/analysis-log.md).
- Keep the open questions in [docs/analysis-log.md](docs/analysis-log.md) up to date.

## Agent skills

- **Filing, querying, or updating GitHub issues** on `jacerle/Ctrl87` (`gh` CLI) → `docs/agents/issue-tracker.md`.
- **Triaging or labelling issues** (canonical five labels) → `docs/agents/triage-labels.md`.
- **Adding or checking domain terms / ADRs** (`GLOSSARY.md`, `docs/adr/`) → `docs/agents/domain.md`.
- **Tagging a firmware release or flashing** (must add end-user release notes to `CHANGELOG.md` before tagging) → `docs/agents/release.md`.
- **Ending a session** (`"wrap up"` / `"avslutt nå"`, or after a finished milestone) → `docs/agents/wrap-up.md`.
