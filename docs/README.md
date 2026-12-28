# CTRL87 documentation

What we know about the Focus Lab CTRL87 and its vendor firmware.

| Document | Contents |
|---|---|
| [safety.md](safety.md) | Risks, recovery paths, and rules before any write to the keyboard. **Read first.** |
| [handover.md](handover.md) | Current state and the options for the next hardware step. **Start here when resuming.** |
| [hardware.md](hardware.md) | SoC, CPU core, memory map, peripherals, USB controller. |
| [firmware-image.md](firmware-image.md) | Vendor firmware files and the `ABIN` image format. |
| [flash-map.md](flash-map.md) | Flash layout, flash driver, and where the firmware update is (not) written. |
| [asset-partition.md](asset-partition.md) | Shared versioned binary contract for the Bank B **Asset Partition** (`0x78000`–`0xED000`, 468 KiB). |
| [release-manifest.md](release-manifest.md) | GitHub Release contract and v1 **Release Manifest** schema for `ctrl87-companion`. |
| [xloader-protocol.md](xloader-protocol.md) | NationalChip Sagitta USB boot ROM protocol (`JP1` BOOT mode) and flash dump. |
| [update-protocol.md](update-protocol.md) | How the vendor web driver updates the keyboard over WebHID. |
| [layout.md](layout.md) | Key matrix (firmware 7 × 16 key index, default keymap) and the vendor web driver's layout. |
| [lighting-fw113.md](lighting-fw113.md) | fw 1.13's lighting (static analysis, 2026-11-17): Fn keys, settings, engine, the 20 key modes and 4 logo modes, Caps Lock, idle. |
| [display-fw113.md](display-fw113.md) | fw 1.13's display (static analysis, 2026-11-18): where its pictures and animations are, their formats, how it draws them, and how to extract them. |
| [firmware-plan.md](firmware-plan.md) | Plan for a first minimal own firmware (USB keyboard in bank A), with milestones. |
| [wishlist.md](wishlist.md) | Features we want in the open firmware, with notes on what they depend on. |
| [analysis-log.md](analysis-log.md) | Dated log of findings, and the list of open questions. |

Conventions: **Confirmed** means checked against the firmware or the device, with the
evidence named. **Hypothesis** means a likely explanation that is not yet verified.
