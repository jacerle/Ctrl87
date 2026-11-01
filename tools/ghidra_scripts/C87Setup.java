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
