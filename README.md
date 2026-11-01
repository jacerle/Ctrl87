# Ctrl87

Open firmware for the Focus Lab CTRL 87.

> **Status: research.** There is no firmware here yet. We are documenting the hardware and the
> vendor firmware so that we can build open firmware (target: [RMK](https://github.com/rmk-rs/rmk))
> **without losing the ability to go back to the original firmware**. Read
> [docs/safety.md](docs/safety.md) before flashing anything.

## What we know so far

- SoC: `RDM8312B4` (vendor-branded; die probably a NationalChip BLE SoC) with a T-Head XuanTie RV32 core (E906/E907 class) and CLIC.
- USB: Synopsys DWC2 controller (confirmed in the vendor firmware).
- Vendor firmware: RT-Thread with NimBLE (BLE) and a proprietary 2.4 GHz stack. Images are CRC-32 checked, not signed.
- Updates happen in-application over a vendor WebHID protocol.

Details: [docs/](docs/README.md). Tools and Ghidra scripts: [tools/](tools/README.md).
Agent instructions: [AGENTS.md](AGENTS.md).

## Not affiliated

This project is not affiliated with Focus Lab, Swagkeys or the firmware vendor. Vendor firmware
is not redistributed here.
