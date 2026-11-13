// Pre-analysis setup for the CTRL87 application image.
// Import the whole ABIN file (64-byte header included) with BinaryLoader at 0x13002000 (run-ghidra.sh --import).
// Runtime layout, from the bootloader and the app's reset code (docs/hardware.md#memory-map):
//   0x13002000+  flash XIP window. The app remaps it to the active bank (unit at 0xF0200000).
//   0x30002000+  SRAM copy of the first hdr[0x1C] bytes, which the bootloader makes. Code there runs at 0x3000xxxx.
//   0x10002000+  the same SRAM copy (the bootloader jumps to hdr[0x14] here; mtvt points here).
//   0x20002000+  the same SRAM copy as data; the rest of SRAM (gp, bss, stack) follows it.
// @category CTRL87
import ghidra.app.script.GhidraScript;
import ghidra.program.model.address.Address;
import ghidra.program.model.lang.Register;
import ghidra.program.model.mem.Memory;
import ghidra.program.model.mem.MemoryBlock;
import ghidra.program.model.symbol.SourceType;
import java.math.BigInteger;

public class C87Setup extends GhidraScript {
    static final long FLASH = 0x13002000L, SRAM_X = 0x30002000L, SRAM_I = 0x10002000L, SRAM_D = 0x20002000L;
    static final long SRAM_END = 0x20040000L;

    @Override
    protected void run() throws Exception {
        Memory mem = currentProgram.getMemory();
        MemoryBlock flash = mem.getBlock(toAddr(FLASH));
        flash.setName("flash_app");
        flash.setPermissions(true, false, true);
        if (mem.getInt(toAddr(FLASH)) != 0x4E494241) {
            throw new IllegalStateException("no ABIN header at 0x13002000; import the whole update file");
        }
        long entry = mem.getInt(toAddr(FLASH + 0x14)) & 0xFFFFFFFFL;
        long copyLen = mem.getInt(toAddr(FLASH + 0x1C)) & 0xFFFFFFFFL;
        long load = mem.getInt(toAddr(FLASH + 0x20)) & 0xFFFFFFFFL;
        if (load != SRAM_I) {
            throw new IllegalStateException(String.format("unexpected load address 0x%08X", load));
        }

        // Only one view of each byte is executable, so auto-analysis does not disassemble code at an address where
        // its PC-relative targets come out wrong: the copied part runs at 0x3000xxxx, the rest from flash.
        // The reset handler is the exception: it runs at 0x10002180 and is disassembled explicitly below.
        mem.split(flash, toAddr(FLASH + copyLen));
        MemoryBlock head = mem.getBlock(toAddr(FLASH));
        head.setName("flash_sram_image");
        head.setPermissions(true, false, false);
        flash = mem.getBlock(toAddr(FLASH + copyLen));
        flash.setName("flash_app");
        mem.createByteMappedBlock("sram_x", toAddr(SRAM_X), toAddr(FLASH), copyLen, false).setPermissions(true, true, true);
        mem.createByteMappedBlock("sram_i", toAddr(SRAM_I), toAddr(FLASH), copyLen, false).setPermissions(true, false, false);
        mem.createByteMappedBlock("sram_d", toAddr(SRAM_D), toAddr(FLASH), copyLen, false).setPermissions(true, true, false);
        mem.createUninitializedBlock("ram_lo", toAddr(0x20000000L), SRAM_D - 0x20000000L, false).setPermissions(true, true, false);
        mem.createUninitializedBlock("ram", toAddr(SRAM_D + copyLen), SRAM_END - SRAM_D - copyLen, false)
                .setPermissions(true, true, false);

        // The reset handler starts with "auipc gp, hi; addi gp, gp, lo".
        long off = entry - SRAM_I;
        int auipc = mem.getInt(toAddr(FLASH + off)), addi = mem.getInt(toAddr(FLASH + off + 4));
        if ((auipc & 0xFFF) != 0x197 || (addi & 0xFFFFF) != 0x18193) {
            throw new IllegalStateException("reset handler does not start with auipc/addi gp");
        }
        long gp = (entry + (auipc & 0xFFFFF000L) + (addi >> 20)) & 0xFFFFFFFFL;
        Register gpReg = currentProgram.getRegister("gp");
        for (MemoryBlock b : mem.getBlocks()) {
            if (b.isExecute() || b.getName().equals("sram_i")) {
                currentProgram.getProgramContext().setValue(gpReg, b.getStart(), b.getEnd(), BigInteger.valueOf(gp));
            }
        }
        println(String.format("C87Setup: entry 0x%08X, SRAM copy 0x%X bytes, gp 0x%08X", entry, copyLen, gp));

        createLabel(toAddr(FLASH), "abin_header", true, SourceType.USER_DEFINED);
        createLabel(toAddr(SRAM_I), "abin_header_sram", true, SourceType.USER_DEFINED);
        Address reset = toAddr(entry);
        disassemble(reset);
        createFunction(reset, "reset_handler");
        currentProgram.getSymbolTable().addExternalEntryPoint(reset);

        // CLIC vector table right after the header (mtvt = load + 0x40), up to the reset handler. Entries point into the
        // SRAM copy (0x3000xxxx) or into flash (0x1300xxxx).
        Address mtvt = toAddr(SRAM_I + 0x40);
        createLabel(mtvt, "clic_vector_table", true, SourceType.USER_DEFINED);
        int vectors = 0;
        for (long i = 0; i < (entry - mtvt.getOffset()) / 4; i++) {
            long v = mem.getInt(mtvt.add(4 * i)) & 0xFFFFFFFFL;
            boolean inSram = v >= SRAM_X && v < SRAM_X + copyLen;
            if (!inSram && !(v >= FLASH + copyLen && flash.contains(toAddr(v)))) {
                break;
            }
            Address t = toAddr(v);
            if (getFunctionAt(t) == null) {
                disassemble(t);
                createFunction(t, null);
            }
            vectors++;
        }
        println("C87Setup: " + vectors + " vector entries");

        // Much of the code is only reached through function-pointer tables, so let the analysis look for it.
        setAnalysisOption(currentProgram, "Aggressive Instruction Finder", "true");
    }
}
