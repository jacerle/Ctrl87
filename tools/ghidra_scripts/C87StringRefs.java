// Finds ASCII strings in the image and lists the functions that reference them.
// References may target any flash alias (0x1000_0000, 0x1300_0000, 0x3000_0000).
// Args: <outFile> <substring> [<substring> ...]
// @category CTRL87
import ghidra.app.script.GhidraScript;
import ghidra.program.model.address.Address;
import ghidra.program.model.listing.Function;
import ghidra.program.model.mem.Memory;
import ghidra.program.model.symbol.Reference;
import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;

public class C87StringRefs extends GhidraScript {
    private static final long[] ALIASES = {0x10000000L, 0x13000040L, 0x30000000L};

    @Override
    protected void run() throws Exception {
        String[] a = getScriptArgs();
        Memory mem = currentProgram.getMemory();
        try (PrintWriter w = new PrintWriter(a[0], "UTF-8")) {
            for (int i = 1; i < a.length; i++) {
                byte[] needle = a[i].getBytes(StandardCharsets.US_ASCII);
                Address from = toAddr(0x10002000L);
                while (true) {
                    Address hit = mem.findBytes(from, toAddr(0x1FFFFFFFL), needle, null, true, monitor);
                    if (hit == null) {
                        break;
                    }
                    // Walk back to the start of the C string.
                    Address s = hit;
                    while (mem.contains(s.subtract(1)) && (mem.getByte(s.subtract(1)) & 0xFF) >= 0x20
                            && (mem.getByte(s.subtract(1)) & 0xFF) < 0x7F) {
                        s = s.subtract(1);
                    }
                    long off = s.getOffset() - 0x10000000L;
                    w.printf("== \"%s\" at flash+0x%X%n", a[i], off);
                    for (long base : ALIASES) {
                        Address alias = toAddr(base + off);
                        for (Reference r : getReferencesTo(alias)) {
                            Function f = getFunctionContaining(r.getFromAddress());
                            w.printf("   ref from %s in %s%n", r.getFromAddress(),
                                    f == null ? "?" : f.getName() + "@" + f.getEntryPoint());
                        }
                    }
                    from = hit.add(1);
                }
            }
        }
    }
}
