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

/* The tilt (0.32, 0.33): the motor's start and stop, the tilt buttons' handling and the estimate's start-up read run
 * once per press or once; the per-pass check (`tilt::poll`, `tilt::wake_at`) stays in SRAM. */
*(.text.*9ctrl87_fw5motor*)
*(.text.*9ctrl87_m34tilt3key*)
*(.text.*9ctrl87_m34tilt4load*)
*(.text.*9ctrl87_m34tilt5start*)
*(.text.*9ctrl87_m34tilt6finish*)

/* Room for the above (0.32): `power`'s status output (console only) and the battery gauge's picture (Fn+B, the
 * low-battery gauge), the candidates of docs/analysis-log.md 2026-11-17 17:25. */
*(.text.*9ctrl87_m35power6status*)
*(.text.*9ctrl87_m36screen13gauge_picture*)

/* The stored cell reading (0.36): read at start-up, the once-a-minute decision whether to store, and the store (the
 * flash commands it calls stay in SRAM, as for every caller). */
*(.text.*9ctrl87_m37battery4load*)
*(.text.*9ctrl87_m37battery9record_mv*)
*(.text.*9ctrl87_m37battery*10plan_store*)
*(.text.*9ctrl87_m37battery5store*)
/* Room for it: the ADC's description for the log and the console (the first history entry, `battery`). */
*(.text.*9ctrl87_m37battery9write_adc*)

/* The cell at rest (0.37): once a minute and for the gauge. */
*(.text.*9ctrl87_m37battery*4rest*)

/* Room for the kscan bounce handling (0.38): the key log's text for an action (console `log keys` only). */
*(.text.*9ctrl87_fw6keymapNtB5_6ActionNtNtCs*4core3fmt5Debug3fmt*)

/* The console's line output (`outln!`, 0.43): only console commands await it, and they run from XIP already; when the
 * keyboard-only commands moved into `App::keyboard_command` it stopped being inlined there and landed in SRAM. */
*(.text.*7console8out_line*)

/* Automatic AFH (0.49): channel-map monitoring, probing, selection, and logging; not SRAM-only roots. */
*(.text.*9ctrl87_fw3afh*)
*(.text.*9ctrl87_m3*afh*)
*(.text.*9ctrl87_m318write_map_channels*)
