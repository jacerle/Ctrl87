// Pre-analysis setup for the CTRL87 application image.
// Import the ABIN payload (file minus 64-byte header) with BinaryLoader at 0x10002000.
// See docs/memory-map.md for the reasoning behind each block.
// @category CTRL87
import ghidra.app.script.GhidraScript;
import ghidra.program.model.address.Address;
import ghidra.program.model.mem.Memory;
import ghidra.program.model.mem.MemoryBlock;
import ghidra.program.model.symbol.SourceType;

public class C87Setup extends GhidraScript {
    @Override
    protected void run() throws Exception {
        Memory mem = currentProgram.getMemory();
        MemoryBlock flash = mem.getBlock(toAddr(0x10002000L));
        flash.setName("flash_app");
        flash.setExecute(true);

        // Code runs from an alias of flash at 0x30000000 (reset code jumps there via auipc).
        MemoryBlock alias = mem.createByteMappedBlock("flash_app_x", toAddr(0x30002000L),
                toAddr(0x10002000L), flash.getSize(), false);
        alias.setPermissions(true, false, true);

        // Read-only data (strings, tables) is addressed through a third window at 0x13000000.
        // That window still contains the 64-byte ABIN header, so 0x13002040 == 0x10002000
        // (found statistically with C87RodataOffset.java: 84 string hits vs. ~25 for any other offset).
        MemoryBlock ro = mem.createByteMappedBlock("flash_app_ro", toAddr(0x13002040L),
                toAddr(0x10002000L), flash.getSize(), false);
        ro.setPermissions(true, false, true);

        // ~650 auipc+jalr calls land in 0x4D002000-0x4D00C000. Their targets are function entries
        // when 0x1D000000 is subtracted (e.g. 0x4D003BF4 -> 0x30003BF4), so this is another
        // view of the same flash (hypothesis: a second XIP window).
        MemoryBlock alias2 = mem.createByteMappedBlock("flash_app_x2", toAddr(0x4D002000L),
                toAddr(0x10002000L), flash.getSize(), false);
        alias2.setPermissions(true, false, true);

        MemoryBlock ram = mem.createUninitializedBlock("ram", toAddr(0x20000000L), 0x40000, false);
        ram.setPermissions(true, true, false);

        Address reset = toAddr(0x10002140L);
        disassemble(reset);
        createFunction(reset, "reset_handler");
        currentProgram.getSymbolTable().addExternalEntryPoint(reset);

        Address zero = toAddr(0x10002180L);
        disassemble(zero);
        createFunction(zero, "zero_words");

        createLabel(toAddr(0x10002000L), "clic_vector_table", true, SourceType.USER_DEFINED);
        println("C87Setup: done");
    }
}
