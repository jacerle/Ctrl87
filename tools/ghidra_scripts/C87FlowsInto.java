// Lists instructions whose call/jump targets fall in an address range, with the containing function.
// Useful for finding calls from the app into code that is not in the image (boot stage, mask ROM).
// Args: <outFile> <loHex> <hiHex>   (hi is exclusive)
// @category CTRL87
import ghidra.app.script.GhidraScript;
import ghidra.program.model.address.Address;
import ghidra.program.model.listing.Function;
import ghidra.program.model.listing.Instruction;
import ghidra.program.model.listing.InstructionIterator;
import java.io.PrintWriter;

public class C87FlowsInto extends GhidraScript {
    @Override
    protected void run() throws Exception {
        String[] a = getScriptArgs();
        long lo = Long.parseUnsignedLong(a[1].replace("0x", ""), 16);
        long hi = Long.parseUnsignedLong(a[2].replace("0x", ""), 16);
        try (PrintWriter w = new PrintWriter(a[0], "UTF-8")) {
            InstructionIterator it = currentProgram.getListing().getInstructions(true);
            while (it.hasNext()) {
                Instruction ins = it.next();
                for (Address t : ins.getFlows()) {
                    long v = t.getOffset() & 0xFFFFFFFFL;
                    if (v < lo || v >= hi) {
                        continue;
                    }
                    Function f = getFunctionContaining(ins.getAddress());
                    w.printf("%s  %-28s -> 0x%08X  in %s%n", ins.getAddress(), ins,
                            v, f == null ? "(no function)" : f.getName() + "@" + f.getEntryPoint());
                }
            }
        }
    }
}
