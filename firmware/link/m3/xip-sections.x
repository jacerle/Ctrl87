/* Code of M3 that runs from flash (link.x includes this inside the .xip output section), besides the `.xip.*` sections
 * (src/xip.rs: the console commands through xip::Cold, the cache probe).
 *
 * The patterns match the input section names, `.text.<v0-mangled symbol>`; in v0 mangling every path segment is
 * <length><name>. Never list anything that the flash commands or the start-up call: tools/check-xip.py fails the build
 * if they reach XIP.
 */

/* The lighting effects (0.27): stepped once per elapsed millisecond from the polling loop, at most `FRAME_MS` worth
 * per pass while the lighting moves, so they run at the speed of the flash cache without holding up the loop. Too
 * large for the SRAM next to everything else. */
*(.text.*9ctrl87_fw7effects*)

/* The lighting's cold paths: the settings read at start-up, the Fn keys, the console command's helpers. */
*(.text.*9ctrl87_m39backlight4load*)
*(.text.*9ctrl87_m39backlight6decode*)
*(.text.*9ctrl87_m39backlight10vendor_key*)
*(.text.*9ctrl87_m39backlight8set_zone*)
*(.text.*9ctrl87_m39backlight3rgb*)
*(.text.*9ctrl87_m39backlight6number*)
*(.text.*9ctrl87_m39backlight8ZoneText*)

/* The frame composition (0.30): once per frame (every 10 or 20 ms), not on every pass; with the dither helpers. */
*(.text.*9ctrl87_m39backlight*7compose*)
*(.text.*9ctrl87_m39backlight6dither*)
*(.text.*9ctrl87_m39backlight5scale*)
