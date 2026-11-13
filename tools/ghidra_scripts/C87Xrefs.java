// Lists references to the given addresses (and their aliases in the other views of the image).
// Args: <outFile> <addrHex> [<addrHex> ...]
// @category CTRL87
import ghidra.app.script.GhidraScript;
import ghidra.program.model.address.Address;
import ghidra.program.model.listing.Function;
import ghidra.program.model.symbol.Reference;
import java.io.PrintWriter;

public class C87Xrefs extends GhidraScript {
    // Views of the same image: flash 0x13xxxxxx, and the SRAM copy at 0x30xxxxxx, 0x10xxxxxx and 0x20xxxxxx.
    // The low 24 bits are the same; only the top byte changes.
    private static final long[] WIN = {0x13000000L, 0x30000000L, 0x10000000L, 0x20000000L};

    @Override
    protected void run() throws Exception {
        String[] a = getScriptArgs();
        try (PrintWriter w = new PrintWriter(a[0], "UTF-8")) {
            for (int i = 1; i < a.length; i++) {
                long low = Long.decode(a[i]) & 0x00FFFFFFL;
                w.printf("== target low=0x%06X%n", low);
                for (long base : WIN) {
                    Address t = toAddr(base | low);
                    for (Reference r : getReferencesTo(t)) {
                        Function f = getFunctionContaining(r.getFromAddress());
                        w.printf("   %s -> %08X  from %s in %s%n", r.getReferenceType(),
                                t.getOffset(), r.getFromAddress(),
                                f == null ? "?" : f.getName() + "@" + f.getEntryPoint());
                    }
                }
            }
        }
    }
}
