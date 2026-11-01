// Estimates how the 0x1300_0000 region maps onto the image by correlating
// lui+addi pointer constants with string start addresses in the image.
// Args: <outFile>
// @category CTRL87
import ghidra.app.script.GhidraScript;
import ghidra.program.model.listing.Instruction;
import ghidra.program.model.listing.InstructionIterator;
import ghidra.program.model.mem.Memory;
import ghidra.program.model.mem.MemoryBlock;
import ghidra.program.model.scalar.Scalar;
import ghidra.program.model.lang.Register;
import java.io.PrintWriter;
import java.util.*;

public class C87RodataOffset extends GhidraScript {
    @Override
    protected void run() throws Exception {
        Memory mem = currentProgram.getMemory();
        MemoryBlock flash = mem.getBlock("flash_app");
        byte[] img = new byte[(int) flash.getSize()];
        flash.getBytes(flash.getStart(), img);
        long base = flash.getStart().getOffset();

        // String starts: >=5 printable chars, NUL-terminated, preceded by NUL.
        List<Long> starts = new ArrayList<>();
        for (int i = 1; i < img.length; i++) {
            if (img[i - 1] != 0) continue;
            int j = i;
            while (j < img.length && img[j] >= 0x20 && img[j] < 0x7F) j++;
            if (j - i >= 5 && j < img.length && img[j] == 0) starts.add(base + i);
        }

        // lui rX, hi ; ... addi rX, rX, lo  (within 6 instructions, only in flash_app view)
        Set<Long> ptrs = new TreeSet<>();
        InstructionIterator it = currentProgram.getListing().getInstructions(flash.getStart(), true);
        while (it.hasNext()) {
            Instruction ins = it.next();
            if (!flash.contains(ins.getAddress())) break;
            String m = ins.getMnemonicString();
            if (!m.equals("lui") && !m.equals("c.lui")) continue;
            Register rd = ins.getRegister(0);
            Long hi = null;
            for (Object o : ins.getOpObjects(1)) if (o instanceof Scalar s) hi = (s.getUnsignedValue() << 12) & 0xFFFFFFFFL;
            if (rd == null || hi == null || (hi >>> 24) != 0x13) continue;
            Instruction n = ins.getNext();
            for (int k = 0; k < 6 && n != null; k++, n = n.getNext()) {
                String nm = n.getMnemonicString();
                if ((nm.equals("addi") || nm.equals("c.addi")) && rd.equals(n.getRegister(0))) {
                    Object[] src = n.getOpObjects(nm.equals("addi") ? 1 : 0);
                    if (nm.equals("addi") && !(src.length > 0 && rd.equals(src[0]))) break;
                    for (Object o : n.getOpObjects(nm.equals("addi") ? 2 : 1))
                        if (o instanceof Scalar s) ptrs.add((hi + s.getSignedValue()) & 0xFFFFFFFFL);
                    break;
                }
            }
        }

        Map<Long, Integer> hist = new HashMap<>();
        for (long p : ptrs) {
            for (long s : starts) {
                long d = s - p;
                if (Math.abs(d + 0x03000000L) < 0x100000L || Math.abs(d) < 0x100000L || Math.abs(d - 0x1D000000L) < 0x100000L) {
                    hist.merge(d, 1, Integer::sum);
                }
            }
        }
        List<Map.Entry<Long, Integer>> top = new ArrayList<>(hist.entrySet());
        top.sort((x, y) -> y.getValue() - x.getValue());
        try (PrintWriter w = new PrintWriter(getScriptArgs()[0], "UTF-8")) {
            w.printf("strings=%d pointers(0x13xxxxxx)=%d%n", starts.size(), ptrs.size());
            w.printf("min ptr=0x%08X max ptr=0x%08X%n", ((TreeSet<Long>) ptrs).first(), ((TreeSet<Long>) ptrs).last());
            for (int i = 0; i < Math.min(15, top.size()); i++) {
                long d = top.get(i).getKey();
                w.printf("delta image-ptr = %s0x%X  hits=%d%n", d < 0 ? "-" : "+", Math.abs(d), top.get(i).getValue());
            }
        }
    }
}
