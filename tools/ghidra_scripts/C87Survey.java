// Survey of an analysed CTRL87 image.
// Args: <outFile>
// Writes: histogram of LUI upper immediates (hints at peripheral/RAM/ROM bases),
// call/jump targets outside mapped memory, and custom-opcode instruction counts.
// @category CTRL87
import ghidra.app.script.GhidraScript;
import ghidra.program.model.address.Address;
import ghidra.program.model.listing.Instruction;
import ghidra.program.model.listing.InstructionIterator;
import ghidra.program.model.scalar.Scalar;
import java.io.PrintWriter;
import java.util.Map;
import java.util.TreeMap;

public class C87Survey extends GhidraScript {
    @Override
    protected void run() throws Exception {
        Map<Long, Integer> lui = new TreeMap<>();
        Map<Long, Integer> extTargets = new TreeMap<>();
        Map<String, Integer> mnem = new TreeMap<>();
        InstructionIterator it = currentProgram.getListing().getInstructions(true);
        while (it.hasNext()) {
            Instruction ins = it.next();
            String m = ins.getMnemonicString();
            mnem.merge(m, 1, Integer::sum);
            if (m.equals("lui") || m.equals("c.lui")) {
                for (Object o : ins.getOpObjects(1)) {
                    if (o instanceof Scalar s) {
                        long v = (s.getUnsignedValue() << 12) & 0xFFFFFFFFL;
                        lui.merge(v & 0xFFFF0000L, 1, Integer::sum);
                    }
                }
            }
            for (Address t : ins.getFlows()) {
                if (currentProgram.getMemory().getBlock(t) == null) {
                    extTargets.merge(t.getOffset() & 0xFFFFF000L, 1, Integer::sum);
                }
            }
        }
        try (PrintWriter w = new PrintWriter(getScriptArgs()[0], "UTF-8")) {
            w.printf("functions=%d%n", currentProgram.getFunctionManager().getFunctionCount());
            w.println("== LUI upper values (masked to 64 KiB), count");
            lui.forEach((k, v) -> w.printf("0x%08X  %d%n", k, v));
            w.println("== flow targets outside mapped memory (4 KiB pages), count");
            extTargets.forEach((k, v) -> w.printf("0x%08X  %d%n", k, v));
            w.println("== mnemonics, count");
            mnem.forEach((k, v) -> w.printf("%-16s %d%n", k, v));
        }
    }
}
