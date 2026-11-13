// Lists, per function, the peripheral addresses it references (from Ghidra's references and from the decompiler's
// constant loads/stores), so register blocks can be mapped to drivers.
// Args: <outFile> [<loHex> <hiHex>]   (default range 0xA0000000..0xFFFFFFFF)
// Output: one line per function: entry, size, the referenced addresses (R/W/D = read/write/data), sorted.
// @category CTRL87
import ghidra.app.script.GhidraScript;
import ghidra.program.model.address.Address;
import ghidra.program.model.listing.Function;
import ghidra.program.model.listing.FunctionIterator;
import ghidra.program.model.symbol.RefType;
import ghidra.program.model.symbol.Reference;
import ghidra.program.model.symbol.ReferenceIterator;
import java.io.PrintWriter;
import java.util.Map;
import java.util.TreeMap;

public class C87PeriphRefs extends GhidraScript {
    @Override
    protected void run() throws Exception {
        String[] a = getScriptArgs();
        long lo = a.length > 2 ? Long.decode(a[1]) : 0xA0000000L;
        long hi = a.length > 2 ? Long.decode(a[2]) : 0xFFFFFFFFL;
        try (PrintWriter w = new PrintWriter(a[0], "UTF-8")) {
            FunctionIterator fit = currentProgram.getFunctionManager().getFunctions(true);
            while (fit.hasNext()) {
                Function f = fit.next();
                Map<Long, String> hits = new TreeMap<>();
                for (Address src : f.getBody().getAddresses(true)) {
                    for (Reference r : getReferencesFrom(src)) {
                        long t = r.getToAddress().getOffset();
                        if (!r.getToAddress().isMemoryAddress() || t < lo || t > hi) {
                            continue;
                        }
                        RefType rt = r.getReferenceType();
                        String k = rt.isWrite() ? "W" : rt.isRead() ? "R" : "D";
                        hits.merge(t, k, (x, y) -> x.contains(y) ? x : x + y);
                    }
                }
                if (hits.isEmpty()) {
                    continue;
                }
                StringBuilder sb = new StringBuilder();
                for (Map.Entry<Long, String> e : hits.entrySet()) {
                    sb.append(String.format(" %08X:%s", e.getKey(), e.getValue()));
                }
                w.printf("%s %5d%s%n", f.getEntryPoint(), f.getBody().getNumAddresses(), sb);
            }
        }
    }
}
