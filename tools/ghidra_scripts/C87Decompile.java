// Decompiles the functions containing the given addresses.
// Args: <outFile> <addrHex> [<addrHex> ...]
// @category CTRL87
import ghidra.app.decompiler.DecompInterface;
import ghidra.app.decompiler.DecompileResults;
import ghidra.app.script.GhidraScript;
import ghidra.program.model.listing.Function;
import java.io.PrintWriter;

public class C87Decompile extends GhidraScript {
    @Override
    protected void run() throws Exception {
        String[] a = getScriptArgs();
        DecompInterface d = new DecompInterface();
        d.openProgram(currentProgram);
        try (PrintWriter w = new PrintWriter(a[0], "UTF-8")) {
            for (int i = 1; i < a.length; i++) {
                Function f = getFunctionContaining(toAddr(Long.decode(a[i])));
                if (f == null) {
                    // Not found by auto-analysis: try to define one here (not saved in -readOnly runs).
                    disassemble(toAddr(Long.decode(a[i])));
                    f = createFunction(toAddr(Long.decode(a[i])), null);
                }
                if (f == null) {
                    w.printf("// no function at %s%n%n", a[i]);
                    continue;
                }
                DecompileResults r = d.decompileFunction(f, 120, monitor);
                w.printf("// ===== %s @ %s (requested %s)%n", f.getName(), f.getEntryPoint(), a[i]);
                w.println(r.decompileCompleted() ? r.getDecompiledFunction().getC() : "// failed: " + r.getErrorMessage());
                w.println();
            }
        } finally {
            d.dispose();
        }
    }
}
