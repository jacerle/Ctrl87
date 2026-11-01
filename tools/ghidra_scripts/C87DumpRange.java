// Dumps disassembly for an address range to a text file.
// Args: <outFile> <startHex> <count>
// @category CTRL87
import ghidra.app.script.GhidraScript;
import ghidra.program.model.address.Address;
import ghidra.program.model.listing.Function;
import ghidra.program.model.listing.Instruction;
import java.io.PrintWriter;

public class C87DumpRange extends GhidraScript {
    @Override
    protected void run() throws Exception {
        String[] a = getScriptArgs();
        Address start = toAddr(Long.decode(a[1]));
        int count = Integer.parseInt(a[2]);
        try (PrintWriter w = new PrintWriter(a[0], "UTF-8")) {
            w.printf("functions=%d%n", currentProgram.getFunctionManager().getFunctionCount());
            Instruction ins = getInstructionAt(start);
            if (ins == null) {
                disassemble(start);
                ins = getInstructionAt(start);
            }
            for (int i = 0; i < count && ins != null; i++) {
                Function f = getFunctionAt(ins.getAddress());
                String fn = f != null ? "  <" + f.getName() + ">" : "";
                w.printf("%s  %-40s%s%n", ins.getAddress(), ins.toString(), fn);
                ins = ins.getNext();
            }
        }
    }
}
