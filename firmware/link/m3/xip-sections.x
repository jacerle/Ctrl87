/* M3 fits into SRAM with plenty of room: nothing but the `.xip.*` sections (src/xip.rs: the console commands through
 * xip::Cold, the cache probe) runs from flash. */
