# CTRL87

Open-source firmware and companion flashing tooling for the Focus Lab CTRL87 keyboard.

## Language

**Asset Partition**:
The region of flash in Bank B that stores the **Lighting Tables**, **Key Labels**, and **Display Slots** consumed by the firmware at runtime.
_Avoid_: Media bank, bank B image, resource blob

**Lighting Tables**:
The lookup tables (hue wheel, breathing curve, key grid, and effect paths) used by the keyboard's backlight effects.
_Avoid_: Effect data, LED config

**Display Slot**:
A single picture or animation (whether extracted from stock firmware or supplied by the user) in the **Asset Partition** that the keyboard's display button cycles through.
_Avoid_: Display mode, GIF slot, custom animation

**Key Labels**:
The set of 16 × 12 monochrome glyphs shown on the display when a key is pressed.
_Avoid_: Keycap icons, matrix labels

**Stock Backup**:
A complete dump of the keyboard's flash containing the original vendor firmware and pairing data, kept on the user's computer for full restoration and asset extraction.
_Avoid_: Dump file, vendor image

**Asset Library**:
The local folder on the user's computer managed by the flasher, holding the extracted **Lighting Tables**, **Key Labels**, stock **Display Slots**, and any custom pictures or animations ready to be packed into the **Asset Partition**.
_Avoid_: Asset cache, media folder, workspace

**Release Manifest**:
The versioned JSON metadata file published on each GitHub Release alongside the firmware image and checksums, declaring the image hash, firmware version, and **Asset Partition** format version for `ctrl87-companion`.
_Avoid_: Release metadata, update json, firmware index
