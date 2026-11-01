// Finds LUI instructions whose upper value matches a prefix and prints context.
// Args: <outFile> <hexPrefix> <prefixBits> [<contextInstructions>]
// Example: out.txt 0x4F540000 16 12
// @category CTRL87
import ghidra.app.script.GhidraScript;
import ghidra.program.model.listing.Function;
import ghidra.program.model.listing.Instruction;
import ghidra.program.model.listing.InstructionIterator;
import ghidra.program.model.scalar.Scalar;
import java.io.PrintWriter;

public class C87FindLui extends GhidraScript {
    @Override
    protected void run() throws Exception {
        String[] a = getScriptArgs();
        long prefix = Long.decode(a[1]);
        int bits = Integer.parseInt(a[2]);
        int ctx = a.length > 3 ? Integer.parseInt(a[3]) : 8;
        long mask = (0xFFFFFFFFL << (32 - bits)) & 0xFFFFFFFFL;
        try (PrintWriter w = new PrintWriter(a[0], "UTF-8")) {
            InstructionIterator it = currentProgram.getListing().getInstructions(true);
            while (it.hasNext()) {
                Instruction ins = it.next();
                String m = ins.getMnemonicString();
                if (!m.equals("lui") && !m.equals("c.lui")) {
                    continue;
                }
                for (Object o : ins.getOpObjects(1)) {
                    if (!(o instanceof Scalar s)) {
                        continue;
                    }
                    long v = (s.getUnsignedValue() << 12) & 0xFFFFFFFFL;
                    if ((v & mask) != (prefix & mask)) {
                        continue;
                    }
                    Function f = getFunctionContaining(ins.getAddress());
                    w.printf("== %s in %s  lui=0x%08X%n", ins.getAddress(),
                            f == null ? "?" : f.getName() + "@" + f.getEntryPoint(), v);
                    Instruction c = ins;
                    for (int i = 0; i < ctx && c != null; i++) {
                        w.printf("   %s  %s%n", c.getAddress(), c);
                        c = c.getNext();
                    }
                }
            }
        }
    }
}
