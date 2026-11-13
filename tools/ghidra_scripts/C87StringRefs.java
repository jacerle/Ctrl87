// Finds ASCII strings in the image and lists the code that references them.
// The image is in flash at 0x13002000; its first hdr[0x1C] bytes are also in SRAM at 0x30002000, 0x10002000 and 0x20002000.
// Ghidra's auto-analysis does not turn "lui rX, hi; addi rY, rX, lo" pairs into references, so the script also scans for
// such pairs itself ("pair" lines).
// Args: <outFile> <substring> [<substring> ...]
// @category CTRL87
import ghidra.app.script.GhidraScript;
import ghidra.program.model.address.Address;
import ghidra.program.model.lang.Register;
import ghidra.program.model.listing.Function;
import ghidra.program.model.listing.Instruction;
import ghidra.program.model.listing.InstructionIterator;
import ghidra.program.model.mem.Memory;
import ghidra.program.model.scalar.Scalar;
import ghidra.program.model.symbol.Reference;
import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;
import java.util.*;

public class C87StringRefs extends GhidraScript {
    private static final long FLASH = 0x13002000L;
    private static final long[] SRAM = {0x30002000L, 0x10002000L, 0x20002000L};

    private Map<Long, List<Address>> pairs() {
        Map<Long, List<Address>> out = new HashMap<>();
        InstructionIterator it = currentProgram.getListing().getInstructions(true);
        while (it.hasNext() && !monitor.isCancelled()) {
            Instruction ins = it.next();
            String m = ins.getMnemonicString();
            Register rs1;
            Object imm;
            if (m.equals("addi") && ins.getNumOperands() == 3) {
                rs1 = ins.getRegister(1);
                imm = ins.getOpObjects(2).length > 0 ? ins.getOpObjects(2)[0] : null;
            } else if (m.equals("c.addi") && ins.getNumOperands() == 2) {
                rs1 = ins.getRegister(0);
                imm = ins.getOpObjects(1).length > 0 ? ins.getOpObjects(1)[0] : null;
            } else {
                continue;
            }
            if (rs1 == null || !(imm instanceof Scalar lo)) {
                continue;
            }
            Instruction p = ins.getPrevious();
            for (int i = 0; i < 8 && p != null; i++, p = p.getPrevious()) {
                String pm = p.getMnemonicString();
                if ((pm.equals("lui") || pm.equals("c.lui")) && rs1.equals(p.getRegister(0))
                        && p.getOpObjects(1).length > 0 && p.getOpObjects(1)[0] instanceof Scalar hi) {
                    long v = ((hi.getUnsignedValue() << 12) + lo.getSignedValue()) & 0xFFFFFFFFL;
                    out.computeIfAbsent(v, k -> new ArrayList<>()).add(ins.getAddress());
                    break;
                }
                if (rs1.equals(p.getRegister(0))) {
                    break; // rs1 overwritten by something else
                }
            }
        }
        return out;
    }

    private String where(Address a) {
        Function f = getFunctionContaining(a);
        return a + " in " + (f == null ? "?" : f.getName() + "@" + f.getEntryPoint());
    }

    @Override
    protected void run() throws Exception {
        String[] a = getScriptArgs();
        Memory mem = currentProgram.getMemory();
        long copyLen = mem.getInt(toAddr(FLASH + 0x1C)) & 0xFFFFFFFFL;
        Map<Long, List<Address>> pairs = pairs();
        try (PrintWriter w = new PrintWriter(a[0], "UTF-8")) {
            for (int i = 1; i < a.length; i++) {
                byte[] needle = a[i].getBytes(StandardCharsets.US_ASCII);
                Address from = toAddr(FLASH);
                while (true) {
                    Address hit = mem.findBytes(from, mem.getBlock("flash_app").getEnd(), needle, null, true, monitor);
                    if (hit == null) {
                        break;
                    }
                    // Walk back to the start of the C string.
                    Address s = hit;
                    while (mem.contains(s.subtract(1)) && (mem.getByte(s.subtract(1)) & 0xFF) >= 0x20
                            && (mem.getByte(s.subtract(1)) & 0xFF) < 0x7F) {
                        s = s.subtract(1);
                    }
                    long off = s.getOffset() - FLASH;
                    w.printf("== \"%s\" at %s (image offset 0x%X)%n", a[i], s, off);
                    List<Long> bases = new ArrayList<>(List.of(FLASH));
                    if (off < copyLen) {
                        for (long b : SRAM) bases.add(b);
                    }
                    for (long base : bases) {
                        for (Reference r : getReferencesTo(toAddr(base + off))) {
                            w.printf("   ref  from %s%n", where(r.getFromAddress()));
                        }
                        for (Address p : pairs.getOrDefault(base + off, List.of())) {
                            w.printf("   pair at   %s%n", where(p));
                        }
                    }
                    from = hit.add(1);
                }
            }
        }
    }
}
