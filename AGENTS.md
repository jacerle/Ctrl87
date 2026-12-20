# Agent instructions – CTRL87 open firmware

Goal: open-source firmware for the Focus Lab **CTRL87** keyboard (sold by Swagkeys), built on
[RMK](https://github.com/rmk-rs/rmk), and possibly upstreamed later.

## Conversation and language

- Reply to the user in **English** (since 2026-11-17; earlier sessions used Norwegian, and the user may still write
  in Norwegian).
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
  of what Windows already exposes (PnP properties, descriptors) is fine.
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
- `firmware/` – open-source firmware. **Active target is M4 (RMK)**; use
  `CTRL87_EMU_GROUPS=smoke tools/build-firmware.sh rmk` for fast iteration (~25 s), `CTRL87_SKIP_BUILD=1` to reuse the
  last build for emulator groups, and full `tools/build-firmware.sh rmk` before final commit/push. Rust runs in a
  container via `tools/rust-env.sh <cmd>` (not on host `PATH`). Bank A XIP is near its `0x1306E000` ceiling: prefer
  small `const` tables and single `outln!` sites over extra format/division code (see `docs/firmware-plan.md`). Do not
  build or update M3 (`ctrl87-m3`) unless explicitly requested.
- `tools/` – our scripts (fetch vendor files, Ghidra headless scripts, console/flashing). See
  [tools/README.md](tools/README.md). Live read-only diagnostics on `ctrl87-rmk`: `tools/c87-console.py info` (drains
  the buffered wireless session log on connect) and `tools/radio-session.py` (per-stretch wireless summary).
- `work/` – git-ignored scratch; inventory and host tooling notes in [docs/work-files.md](docs/work-files.md). Host
  Python is stdlib-only (`work/venv` holds pinned `unicorn` from `tools/requirements-emu.txt`).
- **Companion flasher (`../../ctrl87-flasher`, read its `AGENTS.md` first):** changing CDC-ACM console output, Bank B
  Asset Partition, or release manifest? Update `crates/ctrl87-core/src/config.rs` and
  `crates/ctrl87-gtk/src/config_view.rs`, then verify with `./scripts/check.sh` and `./scripts/screenshot.sh`.

## Documentation rules

- Separate **confirmed** facts from **hypotheses**. Write how something was confirmed
  (which address/function/string), so others can check it.
- Add new findings to the relevant doc, and add a dated entry to [docs/analysis-log.md](docs/analysis-log.md).
- Keep the open questions in [docs/analysis-log.md](docs/analysis-log.md) up to date.

## Agent skills

- **Filing, querying, or updating GitHub issues** on `jacerle/Ctrl87` (`gh` CLI) → `docs/agents/issue-tracker.md`.
- **Triaging or labelling issues** (canonical five labels) → `docs/agents/triage-labels.md`.
- **Adding or checking domain terms / ADRs** (`GLOSSARY.md`, `docs/adr/`) → `docs/agents/domain.md`.
- **Ending a session** (`"wrap up"` / `"avslutt nå"`, or after a finished milestone) → `docs/agents/wrap-up.md`.
