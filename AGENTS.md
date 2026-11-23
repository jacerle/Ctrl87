# Agent instructions – CTRL87 open firmware

Goal: open-source firmware for the Focus Lab **CTRL87** keyboard (sold by Swagkeys), preferably
built on [RMK](https://github.com/rmk-rs/rmk), and possibly upstreamed later. The project
is in the **research phase**: we document the hardware and vendor firmware before writing code.

## Conversation and language

- Reply to the user in **English** (since 2026-11-17; earlier sessions used Norwegian, and the user may still write
  in Norwegian).
- Write everything in the repo (docs, code, comments, commits) in **English**, so it can be upstreamed.

## Agent tooling (oh-my-pi)

Sessions run in oh-my-pi (`omp`, 18.22.0 when this was mapped on 2026-11-17). Assume the tools below are available
and use them; if one is missing in a later session, say so instead of working around it silently. Harness docs:
`omp://` (e.g. `omp://tools/eval.md`).

- **Files and search:** `read` (files, directories, URLs, PDFs, SQLite, archives, JSON with jq; line ranges and
  `:raw`), `write`, `edit` (hash-anchored patches; re-read after each edit), `grep`, `glob`, `ast_edit` and the
  `ast-grep`/`sg` builtins for structural code edits, `lsp` (definitions, references, diagnostics: use it for code
  intelligence in `firmware/` and `kernel/`).
- **Running things:** `bash` (persistent; long jobs go to the background and report back by themselves, so do not
  poll them), `eval` (Python or Bun kernel; `sh()` inside), `debug` (DAP debugger), `web_search`.
- **`eval` namespaces:** `commit` (selective commits of the agent's own lines: use it instead of `git add`/`git
  commit`), `dsm` (binary-analysis databases, next to Ghidra), `agent`/`workpool` (background subagents), `browser`
  (real browser tabs), `judge`/`completion` (model calls), `archive` (past sessions and prompts).
- **The user:** `ask` shows an HTML form and waits for the answer. Use it for every approval of a device action
  ("Hard safety rules") and for choices with real trade-offs. The agent cannot enter the `sudo` password: ask the
  user to run `sudo` commands (`insmod`, `usbreset`, `systemctl`) and to report the output.
- **Subagents:** `task` with `scout` (read-only exploration), `reviewer` and `security-reviewer` (code audits),
  `task` (general), `sonic` (mechanical edits); `wait` blocks on own jobs; `todo` tracks multi-step work.
- **Internal URLs:** `local://` (shared notes), `artifact://` (spilled output), `agent://`, `history://`, `proc://`
  (jobs; `proc://<id>/kill`), `issue://`/`pr://` and the `github` tool (GitHub), `skill://`, `omp://`.
- **Not available:** no skills (`omp skill list`), no MCP servers (`omp mcp list`), no plugins (`omp plugin list`).
  Documented in `omp://tools/` but not enabled in the sessions so far: `ida`, `computer`, `tts`, `checkpoint`/
  `rewind`, `generate_image`, `security_scan`, the memory tools.

## Ending a session

Agents cannot see the user's token or usage limit. The user says when to wrap up
(e.g. "wrap up" / "avslutt nå", typically at about 75 % of their limit). Then:
1. start no new tasks; finish the step in progress or stop it at a safe point
   (never mid-write to a device);
2. commit all work (never anything under `work/` or vendor material);
3. update `docs/handover.md`: header line with date and time, what was done, the exact
   next step and its commands, and where the keyboard and dongle are now;
4. commit the handover and confirm that `git status` is clean.

Also, without being asked: commit and update `docs/handover.md` after each finished
milestone, so an abrupt end loses little.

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
- Vendor files are downloaded into `work/` (git-ignored) by `tools/fetch-vendor-firmware.sh` (Linux) or
  `tools/fetch-vendor-firmware.ps1` (Windows), which also check the SHA-256 sums.

## Repo layout

- `docs/` – everything we have learned. Start with [docs/README.md](docs/README.md).
- `tools/` – our scripts (fetch vendor files, Ghidra headless scripts). See [tools/README.md](tools/README.md).
- `work/` – git-ignored scratch: vendor firmware, Ghidra project, script output.

## Local vendor files and dumps (git-ignored)

Vendor code or device dumps: never commit. SHA-256 prefixes as in the docs; details in [docs/handover.md](docs/handover.md),
[docs/safety.md](docs/safety.md), [tools/README.md](tools/README.md).

| Path | What | Origin | Used for |
|---|---|---|---|
| `work/fw/c87_keyboard_0113.bin` (+ `c87_app_0113_payload_at_0x10002000.bin`) | Keyboard fw 1.13 update file (`edc81143…`) and its payload | `tools/fetch-vendor-firmware.sh`/`.ps1` (SHA-256 checked) | `work/ghidra`, `abin.py`, `c87-keymap.py` |
| `work/fw/c87_dongle_0105.bin` (+ `c87_dongle_0105_payload_at_0x10004000.bin`) | Dongle fw 1.05 update file (`9284b623…`) and its payload | same fetch scripts | `work/ghidra-dongle` |
| `work/fw/c87_dongle_installed_0102.bin` | Dongle's installed fw `0x0102` (73,036 bytes, `70a2897c…`) | Bank A image at `0x2000` of `dongle-flash-1.bin` (not fetched) | `work/ghidra-dongle-0102` |
| `work/xloader/flash-1.bin`, `flash-2.bin` | Keyboard full 1 MiB dumps, 2026-11-13 18:48/18:50, original state, identical (`a569e3d7…`) | `xloader.py dump` | **The way back**: `xloader.py restore work/xloader/flash-1.bin` |
| `work/xloader/flash-rmk04.bin` | Keyboard flash 2026-11-14 13:12: RMK 0.4 + Vial settings in bank A, 1.13 in bank B (`4940c020…`) | `xloader.py dump` | Way back to RMK 0.4 (handover.md) |
| `work/xloader/flash-3-after-h4.bin` | Keyboard dump after write test H4 (`6cff51c0…`) | `xloader.py dump` | History only |
| `work/xloader/dongle-flash-1.bin` | Dongle full 256 KiB flash (`8d46244e…`); `dongle-flash-2-512k.bin` (`b5bf29a8…`, first 256 KiB equal) and `dongle-flash-3-prewrite.bin` (= 1) | `xloader.py dump` | Dongle way back; `emu-vendor.py` |
| `work/xloader/ff-4k.bin` | 4 KiB of `0xFF` | Python one-liner (safety.md) | `write 0x2000`: erases bank A's first sector, so bank B (1.13) boots |
| `work/xloader/c87-0113-dev-bankA.bin` | 1.13 as `C87-dev`, `bin_boot_ver` 2 | `abin.py build` | Bank A write test (2026-11-13) |
| `work/xloader/test-4k.bin`, `dongle-test-4k.bin`, `binh.bin` | Write-test patterns; first 4 KiB of `flash-1.bin` (`BINH`) | handover.md, safety.md, tools/README.md | Write tests H3 / dongle; disassembly |
| `work/xloader/*.txt` | Per-run logs `<date>-<time>-<command>.txt` | `xloader.py` | What was sent to the device, when |
| `work/rom/rom-0-10000.bin`, `dongle-rom-0-10000.bin` | Mask ROM 64 KiB, keyboard / dongle, identical (`c2b759bb…`) | Our firmware's console / RAM probe | `emu-vendor.py --rom` default |
| `work/emu-vendor/kbd-113-bankA.bin` | Keyboard 1 MiB dump with 1.13 in bank A | Keyboard dump | `emu-vendor.py`, `compare-radio.py keyboard`, `build-firmware.sh` |
| `work/nationalchip/` | bootx v1.13.9 (`bootx`, `v1139/`), NCDownloader 1.5.4 (`x/`), `sagitta_boot.bin` (`f3ba1845…`) | NationalChip downloads; `tools/fetch-sagitta-boot.py` | `xloader.py` RAM loader (default) |
| `work/webdriver/` | The vendor web-driver JavaScript | Vendor web driver site | Protocol analysis |
| `work/ghidra` / `work/ghidra-v1-payload` | `c87`: `c87_keyboard_0113.bin` at `0x13002000` / old import of the payload (addresses `0x40` off) | `tools/run-ghidra.sh --import` | Keyboard decompilation |
| `work/ghidra-dongle` / `work/ghidra-dongle-0102` | `dongle`: 1.05 / installed `0x0102` | `work/ghidra_scratch/dongle-ghidra.sh` / `dongle0102-ghidra.sh` | Dongle decompilation |
| `work/ghidra-bootx` | `bootx` (bootx.exe) and `sagitta_s2` (Sagitta stage 2) | Scratch scripts in `work/ghidra_scratch/` | Loader protocol |
| `work/fwbuild/`, `work/console/`, `work/probe-dongle-*.txt` | Our build outputs + emulator logs `emu-*.txt`; console logs; on-air probe logs (0.3–0.7) | `build-firmware.sh`; `c87-console.py`; probe runs | Checks, history |
| `work/emu-vendor/runs/` | Emulator runs of 2026-11-23: fw 1.13 and M3 0.39/0.40 against the dongle models (`fw113-host*.txt`, `m3-*-host105.txt`), flash copies `flash-1.bin` + M3 in bank A (`m3-0.39-flash.bin`, `m3-0.40-flash.bin`), the run script `m3-host105.sh` | `tools/emu-vendor.py --srf-host-fw` | The lost first try (analysis-log.md 2026-11-23) |

Backups outside the repo, `~/Documents/ctrl87-backup/` (with `SHA256SUMS`): `ctrl87-flash-20261113.bin` (= `flash-1.bin`),
`flash-rmk04.bin`, `dongle-flash-1.bin`, `dongle-flash-2-512k.bin`.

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
