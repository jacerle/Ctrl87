# Agent instructions – CTRL87 open firmware

Goal: open-source firmware for the Focus Lab **CTRL87** keyboard (sold by Swagkeys), preferably
built on [RMK](https://github.com/rmk-rs/rmk), and possibly upstreamed later. The project
is in the **research phase**: we document the hardware and vendor firmware before writing code.

## Conversation and language

- Reply to the user in **Norwegian**.
- Write everything in the repo (docs, code, comments, commits) in **English**, so it can be upstreamed.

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
- Vendor files are downloaded into `work/` (git-ignored) by `tools/fetch-vendor-firmware.ps1`,
  which also checks the SHA-256 sums.

## Repo layout

- `docs/` – everything we have learned. Start with [docs/README.md](docs/README.md).
- `tools/` – our scripts (fetch vendor files, Ghidra headless scripts). See [tools/README.md](tools/README.md).
- `work/` – git-ignored scratch: vendor firmware, Ghidra project, script output.

## Documentation rules

- Separate **confirmed** facts from **hypotheses**. Write how something was confirmed
  (which address/function/string), so others can check it.
- Add new findings to the relevant doc, and add a dated entry to [docs/analysis-log.md](docs/analysis-log.md).
- Keep the open questions in [docs/analysis-log.md](docs/analysis-log.md) up to date.

## Tooling notes (Linux host)

- Ghidra 12.2 + Temurin JDK 25 live in `~/.local/share/ghidra-tools`. Use `tools/run-ghidra.sh`
  and `tools/fetch-vendor-firmware.sh` (see [tools/README.md](tools/README.md)).
- The Ghidra project needs the language `RISCV:LE:32:thead` (T-Head XThead + P subset). Install it once per
  Ghidra installation with `tools/ghidra-thead/install.sh`; test it with `python3 tools/ghidra-thead/test_lang.py`.
- Python 3 is available (standard library only on the host; use a venv for extra packages).
- Serial access (`/dev/ttyUSB*`) needs the `dialout` group; see `tools/uart-listen.py`.

## Tooling notes (Windows ARM64 host)

- Ghidra 12.2 lives in `%LOCALAPPDATA%\ghidra-tools\ghidra_12.2_PUBLIC`. It needs **JDK 25**.
  Adoptium has no Windows/ARM64 build of JDK 25, so we use Microsoft OpenJDK 25
  (`%LOCALAPPDATA%\ghidra-tools\jdk-25.*`). `support\launch.properties` has `JAVA_HOME_OVERRIDE` set to it.
- The Ghidra decompiler is x64-only but runs under Windows' x64 emulation.
- There is no Python or Node on the host. Use PowerShell/.NET or Ghidra Java scripts.
- In PowerShell 5.1, avoid `&&`/`||`. Native tools writing to stderr show up as errors even on success (e.g. `git clone`).
