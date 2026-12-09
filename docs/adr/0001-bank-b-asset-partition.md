# Repurpose Bank B as an X-Loader-written Asset Partition

Bank B (`0x78000`–`0xED000`, 468 KiB) is repurposed from an inactive stock firmware bank into a self-describing, checksummed **Asset Partition** holding extracted vendor **Lighting Tables**, **Key Labels**, and **Display Slots** (both stock-extracted and user-supplied). The final 4 KiB sector (`0xED000`–`0xEE000`) is permanently reserved as the ROM-loader exit scratch sector so read-only dumps never overwrite assets. M4 firmware cuts over cleanly to reading this partition (booting and typing normally with lighting effects and display animations disabled if absent or invalid) rather than keeping a dual parser for raw vendor fw 1.13, and assets are written exclusively through `ctrl87-flasher` over the ROM X-Loader.

## Considered Options

- **Keep fw 1.13 in Bank B and use only the erased tail (`0xCA000`–`0xEE000`, 144 KiB)**: preserves zero-migration compatibility and 1-sector fallback to stock, but wastes 327 KiB of flash on an unused firmware image.
- **Keep a dual reader (Asset Partition + raw fw 1.13) in M4**: smoother transition, but M4 is already near Bank A's `0x6E000` XIP ceiling (`0x6C000` B) and `ctrl87-flasher` already owns the backup-extract-flash flow.
- **Upload custom media live over USB while RMK runs**: avoids rebooting into the ROM loader, but adds USB protocol code to a tight Bank A and widens `firmware/src/flash.rs`'s runtime write surface beyond `0x6E000`–`0x78000`.

## Consequences

- Restoring stock firmware requires `ctrl87 restore` from the user's **Stock Backup** rather than erasing one sector of Bank A.
- `ctrl87-flasher` moves `LOADER_EXIT_SECTOR` from `0xD0000` to `0xED000` so exiting the ROM loader after a dump never corrupts the **Asset Partition**.
- Firmware and flasher share a versioned binary contract for the **Asset Partition**; vendor assets remain out of both repositories.
