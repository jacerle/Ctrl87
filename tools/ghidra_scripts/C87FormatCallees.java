// Histogram of functions that receive a format string (containing '%' or '\n') in a0.
// Finds "lui a0,hi ; addi a0,a0,lo ; ... jal target" patterns, so printf-like helpers
// (and whether they are real or empty stubs) can be identified.
// Args: <outFile>
// @category CTRL87
import ghidra.app.script.GhidraScript;
import ghidra.program.model.address.Address;
import ghidra.program.model.listing.Function;
import ghidra.program.model.listing.Instruction;
import ghidra.program.model.listing.InstructionIterator;
import ghidra.program.model.mem.Memory;
import java.io.PrintWriter;
import java.util.Map;
import java.util.TreeMap;

public class C87FormatCallees extends GhidraScript {
    @Override
    protected void run() throws Exception {
        String[] a = getScriptArgs();
        Memory mem = currentProgram.getMemory();
        Map<String, Integer> count = new TreeMap<>();
        Map<String, String> example = new TreeMap<>();
        InstructionIterator it = currentProgram.getListing().getInstructions(toAddr(0x30002000L), true);
        while (it.hasNext() && !monitor.isCancelled()) {
            Instruction ins = it.next();
            if (ins.getAddress().getOffset() >= 0x31000000L) {
                break;
            }
            String m = ins.getMnemonicString();
            if (!(m.equals("jal") || m.equals("c.jal") || m.equals("jalr")) || ins.getFlows().length == 0) {
                continue;
            }
            // Walk back a few instructions for "addi a0,a0,lo" preceded by "lui a0,hi".
            Long hi = null, lo = null;
            Instruction p = ins.getPrevious();
            for (int i = 0; i < 6 && p != null; i++, p = p.getPrevious()) {
                String s = p.toString().replace(" ", "");
                if (lo == null && s.startsWith("addia0,a0,")) {
                    lo = (long) Long.decode(s.substring(10)).intValue();
                } else if (lo != null && s.startsWith("luia0,")) {
                    hi = Long.decode(s.substring(6));
                    break;
                } else if (s.matches("^(c\\.)?(li|mv|lw|lwsp|addi|lui)a0,.*") && lo == null) {
                    break;
                }
            }
            if (hi == null || lo == null) {
                continue;
            }
            long addr = ((hi << 12) + lo) & 0xFFFFFFFFL;
            String str = readCString(mem, addr);
            if (str == null || !(str.contains("%") || str.contains("\n"))) {
                continue;
            }
            Address target = ins.getFlows().length > 0 ? ins.getFlows()[0] : null;
            if (target == null) {
                continue;
            }
            Function f = getFunctionAt(target);
            String key = target + (f != null ? " " + f.getName() : "");
            count.merge(key, 1, Integer::sum);
            example.putIfAbsent(key, str.replace("\n", "\\n"));
        }
        try (PrintWriter w = new PrintWriter(a[0], "UTF-8")) {
            count.entrySet().stream().sorted((x, y) -> y.getValue() - x.getValue()).forEach(e -> {
                Function f = getFunctionAt(toAddr(e.getKey().split(" ")[0].replace("ram:", "")));
                long size = f != null ? f.getBody().getNumAddresses() : -1;
                w.printf("%5d  %-36s size=%-5d e.g. \"%s\"%n", e.getValue(), e.getKey(), size,
                        example.get(e.getKey()));
            });
        }
    }

    private String readCString(Memory mem, long addr) {
        try {
            StringBuilder sb = new StringBuilder();
            for (int i = 0; i < 200; i++) {
                int b = mem.getByte(toAddr(addr + i)) & 0xFF;
                if (b == 0) {
                    return sb.length() > 0 ? sb.toString() : null;
                }
                if ((b < 0x20 || b >= 0x7F) && b != '\n' && b != '\r' && b != '\t') {
                    return null;
                }
                sb.append((char) b);
            }
        } catch (Exception e) {
            return null;
        }
        return null;
    }
}
