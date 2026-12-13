# Local vendor files, dumps, and host tooling (git-ignored)

Reference for the git-ignored `work/` files and host-specific Ghidra/JDK setup. Vendor code or device dumps must never be committed.

## Local vendor files and dumps (`work/`)

SHA-256 prefixes as in the docs; details in [handover.md](handover.md), [safety.md](safety.md), and [tools/README.md](../tools/README.md).

| Path | What | Origin | Used for |
| --- | --- | --- | --- |
| `work/fw/c87_keyboard_0113.bin` (+ `c87_app_0113_payload_at_0x10002000.bin`) | Keyboard fw 1.13 update file (`edc81143…`) and its payload | `tools/fetch-vendor-firmware.sh`/`.ps1` (SHA-256 checked) | `work/ghidra`, `abin.py`, `c87-keymap.py` |
| `work/fw/c87_dongle_0105.bin` (+ `c87_dongle_0105_payload_at_0x10004000.bin`) | Dongle fw 1.05 update file (`9284b623…`) and its payload | same fetch scripts | `work/ghidra-dongle` |
| `work/fw/c87_dongle_installed_0102.bin` | Dongle's installed fw `0x0102` (73,036 bytes, `70a2897c…`) | Bank A image at `0x2000` of `dongle-flash-1.bin` (not fetched) | `work/ghidra-dongle-0102` |
| `work/xloader/flash-1.bin`, `flash-2.bin` | Keyboard full 1 MiB dumps, 2026-11-13 18:48/18:50, original state, identical (`a569e3d7…`) | `xloader.py dump` | **The way back**: `xloader.py restore work/xloader/flash-1.bin` |
| `work/xloader/flash-rmk04.bin` | Keyboard flash 2026-11-14 13:12: RMK 0.4 + Vial settings in bank A, 1.13 in bank B (`4940c020…`) | `xloader.py dump` | Way back to RMK 0.4 (`handover.md`) |
| `work/xloader/flash-3-after-h4.bin` | Keyboard dump after write test H4 (`6cff51c0…`) | `xloader.py dump` | History only |
| `work/xloader/dongle-flash-1.bin` | Dongle full 256 KiB flash (`8d46244e…`); `dongle-flash-2-512k.bin` (`b5bf29a8…`, first 256 KiB equal) and `dongle-flash-3-prewrite.bin` (= 1) | `xloader.py dump` | Dongle way back; `emu-vendor.py` |
| `work/xloader/ff-4k.bin` | 4 KiB of `0xFF` | Python one-liner (`safety.md`) | `write 0xED000`: leaves the loader after a session with no write. Do not write it to `0x2000`: since 2026-12-11 bank B holds the Asset Partition, so erasing bank A leaves no bootable bank |
| `work/xloader/c87-0113-dev-bankA.bin` | 1.13 as `C87-dev`, `bin_boot_ver` 2 | `abin.py build` | Bank A write test (2026-11-13) |
| `work/xloader/test-4k.bin`, `dongle-test-4k.bin`, `binh.bin` | Write-test patterns; first 4 KiB of `flash-1.bin` (`BINH`) | `handover.md`, `safety.md`, `tools/README.md` | Write tests H3 / dongle; disassembly |
| `work/xloader/*.txt` | Per-run logs `<date>-<time>-<command>.txt` | `xloader.py` | What was sent to the device, when |
| `work/rom/rom-0-10000.bin`, `dongle-rom-0-10000.bin` | Mask ROM 64 KiB, keyboard / dongle, identical (`c2b759bb…`) | Our firmware's console / RAM probe | `emu-vendor.py --rom` default |
| `work/emu-vendor/kbd-113-bankA.bin` | Keyboard 1 MiB dump with 1.13 in bank A | Keyboard dump | `emu-vendor.py`, `compare-radio.py keyboard`, `build-firmware.sh` |
| `work/nationalchip/` | bootx v1.13.9 (`bootx`, `v1139/`), NCDownloader 1.5.4 (`x/`), `sagitta_boot.bin` (`f3ba1845…`) | NationalChip downloads; `tools/fetch-sagitta-boot.py` | `xloader.py` RAM loader (default) |
| `work/webdriver/` | The vendor web-driver JavaScript | Vendor web driver site | Protocol analysis |
| `work/ghidra` / `work/ghidra-v1-payload` | `c87`: `c87_keyboard_0113.bin` at `0x13002000` / old import of the payload (addresses `0x40` off) | `tools/run-ghidra.sh --import` | Keyboard decompilation |
| `work/ghidra-dongle` / `work/ghidra-dongle-0102` | `dongle`: 1.05 / installed `0x0102` | `work/ghidra_scratch/dongle-ghidra.sh` / `dongle0102-ghidra.sh` | Dongle decompilation |
| `work/ghidra-bootx` | `bootx` (bootx.exe) and `sagitta_s2` (Sagitta stage 2) | Scratch scripts in `work/ghidra_scratch/` | Loader protocol |
| `work/fwbuild/`, `work/console/`, `work/probe-dongle-*.txt` | Our build outputs + emulator logs `emu-*.txt`; console logs; on-air probe logs (0.3–0.7) | `build-firmware.sh`; `c87-console.py`; probe runs | Checks, history |
| `work/emu-vendor/runs/` | Emulator runs of 2026-11-23: fw 1.13 and M3 0.39/0.40 against the dongle models (`fw113-host*.txt`, `m3-*-host105.txt`), flash copies `flash-1.bin` + M3 in bank A (`m3-0.39-flash.bin`, `m3-0.40-flash.bin`), the run script `m3-host105.sh` | `tools/emu-vendor.py --srf-host-fw` | The lost first try (`analysis-log.md` 2026-11-23) |

Backups outside the repo, `~/Documents/ctrl87-backup/` (with `SHA256SUMS`): `ctrl87-flash-20261113.bin` (= `flash-1.bin`), `flash-rmk04.bin`, `dongle-flash-1.bin`, `dongle-flash-2-512k.bin`, and the `ctrl87-flasher` backups of 2026-12-11: `ctrl87-flash-20261211-2016-rmk054.bin` (`1d724d98…`, M4 0.54 + 1.13 in bank B) and `ctrl87-flash-20261211-2028-rmk056.bin` (`7a27f60b…`, M4 0.56 + 1.13, just before the Asset Partition write), and `ctrl87-flash-20261213-rmk056-assets.bin` (`70b9b6dd…`, M4 0.56 + Asset Partition, `ctrl87 dump` 2026-12-13). The flasher's originals stay in `~/Downloads/` (`ctrl87-backup-<unix time>.bin`, and the Asset Library's `Ctrl87-assets/Firmware/ctrl87-stock-backup-1797016092.bin` = the 20:16 backup).

## Host tooling notes

### Linux host
- Ghidra 12.2 + Temurin JDK 25 live in `~/.local/share/ghidra-tools`. Use `tools/run-ghidra.sh` and `tools/fetch-vendor-firmware.sh` (see [tools/README.md](../tools/README.md)).
- The Ghidra project needs the language `RISCV:LE:32:thead` (T-Head XThead + P subset). Install it once per Ghidra installation with `tools/ghidra-thead/install.sh`; test it with `python3 tools/ghidra-thead/test_lang.py`.
- Python 3 is available (standard library only on the host; use `work/venv` for `unicorn`).
- Serial access (`/dev/ttyUSB*`) needs the `dialout` group; see `tools/uart-listen.py`.

### Windows ARM64 host
- Ghidra 12.2 lives in `%LOCALAPPDATA%\ghidra-tools\ghidra_12.2_PUBLIC`. It needs **JDK 25** (Microsoft OpenJDK 25 in `%LOCALAPPDATA%\ghidra-tools\jdk-25.*`; `support\launch.properties` sets `JAVA_HOME_OVERRIDE`).
- The Ghidra decompiler is x64-only but runs under Windows' x64 emulation.
- There is no Python or Node on the host. Use PowerShell/.NET or Ghidra Java scripts.
- In PowerShell 5.1, avoid `&&`/`||`. Native tools writing to stderr show up as errors even on success (e.g. `git clone`).
