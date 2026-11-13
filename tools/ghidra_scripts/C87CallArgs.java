// Prints every call site of the given functions with the instructions just before the call, to read constant arguments
// (e.g. pin numbers) without decompiling each caller.
// Args: <outFile> <contextInstructions> <funcAddrHex> [<funcAddrHex> ...]
// @category CTRL87
import ghidra.app.script.GhidraScript;
import ghidra.program.model.address.Address;
import ghidra.program.model.listing.Function;
import ghidra.program.model.listing.Instruction;
import ghidra.program.model.symbol.Reference;
import java.io.PrintWriter;
import java.util.ArrayDeque;
import java.util.Deque;

public class C87CallArgs extends GhidraScript {
    @Override
    protected void run() throws Exception {
        String[] a = getScriptArgs();
        int ctx = Integer.parseInt(a[1]);
        try (PrintWriter w = new PrintWriter(a[0], "UTF-8")) {
            for (int i = 2; i < a.length; i++) {
                Address target = toAddr(Long.decode(a[i]));
                w.printf("#### calls to %s%n", target);
                for (Reference r : getReferencesTo(target)) {
                    if (!r.getReferenceType().isFlow()) {
                        continue;
                    }
                    Address from = r.getFromAddress();
                    Function f = getFunctionContaining(from);
                    w.printf("== %s in %s%n", from, f == null ? "?" : f.getName() + "@" + f.getEntryPoint());
                    Deque<Instruction> prev = new ArrayDeque<>();
                    Instruction c = getInstructionAt(from);
                    for (int k = 0; k < ctx && c != null; k++) {
                        c = c.getPrevious();
                        if (c != null) {
                            prev.push(c);
                        }
                    }
                    for (Instruction p : prev) {
                        w.printf("     %s  %s%n", p.getAddress(), p);
                    }
                    w.printf("  -> %s  %s%n", from, getInstructionAt(from));
                }
            }
        }
    }
}
