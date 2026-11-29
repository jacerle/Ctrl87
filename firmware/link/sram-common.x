/* Code shared by all flash-booted apps that must stay in SRAM (mandatory root callees and hot-loop/timing-critical
 * drivers). Included inside `.text` of link.x before `.xip`.
 */

/* Runtime, SoC, watchdog: start-up, sleep, reset, flash/clock helpers. */
*(.text.*9ctrl87_fw2rt*)
*(.text.*9ctrl87_fw3soc*)
*(.text.*9ctrl87_fw3wdt*)

/* Flash commands & helpers (not flash::report, which stays in XIP). */
*(.text.*9ctrl87_fw5flash11read_status*)
*(.text.*9ctrl87_fw5flash12write_enable*)
*(.text.*9ctrl87_fw5flash10wait_ready*)
*(.text.*9ctrl87_fw5flash6settle*)
*(.text.*9ctrl87_fw5flash6verify*)
*(.text.*9ctrl87_fw5flash8read_raw*)
*(.text.*9ctrl87_fw5flash11read_cached*)
*(.text.*9ctrl87_fw5flash14invalidate_xip*)
*(.text.*9ctrl87_fw5flash18check_in_partition*)
*(.text.*9ctrl87_fw5flash9boot_bank*)
*(.text.*9ctrl87_fw5flash15partition_range*)
*(.text.*9ctrl87_fw5flash15settings_sector*)
*(.text.*9ctrl87_fw5flash14battery_sector*)
*(.text.*9ctrl87_fw5flash15with_controller*)
*(.text.*9ctrl87_fw5flash7address*)

/* Clock switch & slow sleep helpers (not switch_to_160mhz formatting or cold peripheral clock setups). */
*(.text.*9ctrl87_fw5clock13divider_field*)
*(.text.*9ctrl87_fw5clock22set_divider_on_crystal*)
*(.text.*9ctrl87_fw5clock13select_source*)
*(.text.*9ctrl87_fw5clock14regulator_mode*)
*(.text.*9ctrl87_fw5clock10set_pmu_24*)
*(.text.*9ctrl87_fw5clock10set_pmu_20*)

/* Crash record runtime path (not describe, report, or test_*). */
*(.text.*9ctrl87_fw5crash12record_crash*)
*(.text.*9ctrl87_fw5crash10note_reset*)
*(.text.*9ctrl87_fw5crash10scan_stack*)
*(.text.*9ctrl87_fw5crash4load*)
*(.text.*9ctrl87_fw5crash5store*)
*(.text.*9ctrl87_fw5crash8checksum*)
*(.text.*9ctrl87_fw5crash9uptime_ms*)
*(.text.*9ctrl87_fw5crash9heartbeat*)

/* Key matrix & kscan hot paths (not matrix::describe or matrix::switch, not kscan::start/stop/configure). */
*(.text.*9ctrl87_fw6matrix4init*)
*(.text.*9ctrl87_fw6matrix4scan*)
*(.text.*9ctrl87_fw6matrix8scan_raw*)
*(.text.*9ctrl87_fw6matrix11rows_closed*)
*(.text.*9ctrl87_fw6matrix8row_mask*)
*(.text.*9ctrl87_fw6matrix6Matrix*)
*(.text.*9ctrl87_fw6matrix12next_release*)
*(.text.*9ctrl87_fw6matrix6now_us*)
*(.text.*9ctrl87_fw6matrix2hw*)
*(.text.*9ctrl87_fw6matrix12mode_pending*)
*(.text.*9ctrl87_fw6matrix18loader_if_esc_held*)
*(.text.*9ctrl87_fw6matrix10key_closed*)
*(.text.*9ctrl87_fw5kscan4poll*)
*(.text.*9ctrl87_fw5kscan5drain*)
*(.text.*9ctrl87_fw5kscan7pending*)
*(.text.*9ctrl87_fw5kscan5is_on*)
*(.text.*9ctrl87_fw5kscan12request_rows*)

/* SmartRF & hot radio transfer/timing functions (Radio::start / early_setup stay in XIP). */
*(.text.*9ctrl87_fw3srf*)
*(.text.*9ctrl87_fw5radio5Radio8tx_start*)
*(.text.*9ctrl87_fw5radio5Radio8rx_start*)
*(.text.*9ctrl87_fw5radio5Radio7rx_poll*)
*(.text.*9ctrl87_fw5radio5Radio9done_poll*)
*(.text.*9ctrl87_fw5radio5Radio11set_channel*)
*(.text.*9ctrl87_fw5radio5Radio14set_rx_timeout*)
*(.text.*9ctrl87_fw5radio5Radio11set_address*)
*(.text.*9ctrl87_fw5radio5Radio8set_gate*)
*(.text.*9ctrl87_fw5radio5Radio4stop*)
*(.text.*9ctrl87_fw5radio5timer*)
*(.text.*9ctrl87_fw5radio10rf_channel*)
*(.text.*9ctrl87_fw5radio3Hop*)

/* USB hot polling & endpoints. */
*(.text.*9ctrl87_fw3usb15poll_interrupts*)
*(.text.*9ctrl87_fw3usb*11EndpointOut*)
*(.text.*9ctrl87_fw3usb*11ControlPipe*)
*(.text.*9ctrl87_fw3usb*3Bus*4poll*)
*(.text.*9ctrl87_fw3usb17abort_in_endpoint*)
*(.text.*9ctrl87_fw3usb13flush_tx_fifo*)
*(.text.*9ctrl87_fw3usb19endpoint_candidates*)
*(.text.*24embassy_usb_synopsys_otg12on_interrupt*)
*(.text.*24embassy_usb_synopsys_otg*8Endpoint*)
*(.text.*24embassy_usb_synopsys_otg*3Bus*4poll*)
*(.text.*24embassy_usb_synopsys_otg*11ControlPipe*)

/* Idle sleep hot-loop helpers (`app::power`; status/command/cost stay in XIP). */
*(.text.*9ctrl87_fw3app5power*4idle*)
*(.text.*9ctrl87_fw3app5power*6decide*)
*(.text.*9ctrl87_fw3app5power*9wake_time*)
*(.text.*9ctrl87_fw3app5power*10slow_sleep*)
*(.text.*9ctrl87_fw3app5power*7measure*)
*(.text.*9ctrl87_fw3app5power*8snapshot*)

/* Core/compiler helpers reachable from SRAM roots and hot paths. */
*(.text.*4core9panicking*)
*(.text.*4core5slice5index*)
*(.text.*4core4cell*panic*)
*(.text.*4core5slice*15len_mismatch_fail*)
*(.text.memset .text.memcpy .text.memmove .text.memcmp)
*(.text.__udivdi3 .text.__umoddi3 .text.__divdi3 .text.__moddi3)
*(.text.*17compiler_builtins*)
