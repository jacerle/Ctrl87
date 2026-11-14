/* Code of the RMK build that runs from flash (link.x includes this inside the .xip output section).
 *
 * The patterns match the input section names, `.text.<v0-mangled symbol>`; in v0 mangling every path segment is
 * <length><name>, so `*3rmk4host3via*` is rmk::host::via. Only code that runs on events (a Vial packet, a console
 * command, a keymap save) or once at start-up belongs here: every task is polled on every pass through the
 * polling loop, so hot code in XIP would run at the speed of the flash cache. Never list anything that the flash
 * commands or the start-up call: tools/check-xip.py fails the build if they reach XIP.
 */

/* Everything after `xip::early_start`: the start-up of the RMK session (USB builder, keymap and its loading, Vial
 * set-up), and the `block_on` loop, which only calls the session's poll (xip::Hot, in SRAM). */
*(.text.*10ctrl87_rmk8main_xip*)
*(.text.*10ctrl87_rmk3run0*)
*(.text.*11embassy_usb7builder*)
*(.text.*11embassy_usb5class3hid5build*)
*(.text.*14alloc_endpoint*)

/* Vial / VIA protocol. */
*(.text.*3rmk4host3via*)

/* RMK's storage: our NorFlash adapter and the legacy keymap reader (store.rs), RMK's storage module and the
 * keymap's loading from it, and sequential-storage. The storage task's `run` is polled through xip::Cold. */
*(.text.*10ctrl87_rmk5store*)
*(.text.*3rmk7storage*)
*(.text.*3rmk4host7storage*)
*(.text.*3rmk30initialize_keymap_and_storage*)
*(.text.*6KeyMap16new_from_storage*)
*(.text.*18sequential_storage*)
/* Only code defined in postcard and serde (and serde impls), not other crates' generics instantiated there: those end
 * in the instantiating crate's name, e.g. `copy_from_slice_impl::<u8>` ending in `_10serde_core`, which
 * console::Line::write_str (SRAM) calls. */
*(.text.*_8postcard2de*)
*(.text.*_8postcard3ser*)
*(.text.*_10serde_core2de*)
*(.text.*_10serde_core3ser*)

/* Console commands: polled through xip::Cold, which is in `.xip.text.cold`. */
*(.text.*9ctrl87_fw7console10run_command*)
*(.text.*9ctrl87_fw7console8cmd_*)
*(.text.*9ctrl87_fw7console7cmd_*)
*(.text.*9ctrl87_fw7console9cmd_*)
*(.text.*9ctrl87_fw7console7hexdump*)
*(.text.*9ctrl87_fw7console9parse_num*)
*(.text.*9ctrl87_fw7console18finish_and_request*)
*(.text.*9ctrl87_fw7console8out_line*)
*(.text.*9ctrl87_fw5flash6report*)
*(.text.*3App7command*)
*(.text.*3App4info*)
*(.text.*10ctrl87_rmk13keymap_status*)
*(.text.*10ctrl87_rmk12keymap_reset*)
