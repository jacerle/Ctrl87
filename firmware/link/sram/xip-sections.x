/* No patterns: used instead of link/<app>/xip-sections.x when CTRL87_ALL_SRAM=1 (tools/build-firmware.sh --all-sram),
 * to measure what XIP costs. Only the `.xip.*` sections (src/xip.rs: console commands through xip::Cold, the cache
 * probe) still run from flash; none of them is polled on every pass. */
