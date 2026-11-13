// Post-analysis for the CTRL87 application: creates functions that auto-analysis misses.
//  1. Targets of tail jumps (j/jal x0) outside the jumping function, e.g. main, which is entered by "j".
//  2. Addresses stored as data (function-pointer tables) whose first instruction allocates a stack frame
//     (addi sp,sp,-N / c.addi16sp / c.addi sp,-N) or is th.ipush (interrupt entry).
// Repeats until nothing new is found. Run by tools/run-ghidra.sh --import.
// @category CTRL87
import ghidra.app.script.GhidraScript;
import ghidra.program.model.address.Address;
import ghidra.program.model.address.AddressSet;
import ghidra.program.model.listing.Bookmark;
import ghidra.program.model.listing.Function;
import ghidra.program.model.listing.Instruction;
import ghidra.program.model.listing.InstructionIterator;
import ghidra.program.model.mem.Memory;
import ghidra.program.model.mem.MemoryBlock;
import ghidra.program.model.symbol.FlowType;
import java.util.LinkedHashSet;
import java.util.Set;

public class C87PostAnalysis extends GhidraScript {
    private boolean isExec(Address a) {
        MemoryBlock b = currentProgram.getMemory().getBlock(a);
        return b != null && b.isExecute() && b.isInitialized();
    }

    private boolean startsWithPrologue(Address a) throws Exception {
        Memory mem = currentProgram.getMemory();
        int h = mem.getShort(a) & 0xFFFF;
        if ((h & 0x3) != 0x3) {
            boolean neg = (h & 0x1000) != 0;
            return neg && ((h & 0xEF83) == 0x6101 || (h & 0xEF83) == 0x0101); // c.addi16sp / c.addi sp
        }
        int w = mem.getInt(a);
        return ((w & 0xFFFFF) == 0x10113 && w < 0) || w == 0x0040000B; // addi sp,sp,-N / th.ipush
    }

    private Set<Address> tailTargets() {
        Set<Address> out = new LinkedHashSet<>();
        InstructionIterator it = currentProgram.getListing().getInstructions(true);
        while (it.hasNext() && !monitor.isCancelled()) {
            Instruction ins = it.next();
            FlowType ft = ins.getFlowType();
            if (!ft.isJump() || !ft.isUnConditional() || ft.isComputed()) continue;
            for (Address t : ins.getFlows()) {
                Function f = getFunctionContaining(ins.getAddress());
                if (getFunctionContaining(t) == null && (f == null || !f.getBody().contains(t)) && isExec(t)) out.add(t);
            }
        }
        return out;
    }

    private Set<Address> pointerTargets() throws Exception {
        Set<Address> out = new LinkedHashSet<>();
        Memory mem = currentProgram.getMemory();
        for (MemoryBlock b : mem.getBlocks()) {
            if (!b.isInitialized() || b.isMapped()) continue;
            for (long off = 0; off + 4 <= b.getSize(); off += 4) {
                long v = mem.getInt(b.getStart().add(off)) & 0xFFFFFFFFL;
                if ((v & 1) != 0) continue;
                Address t;
                try { t = toAddr(v); } catch (Exception e) { continue; }
                if (!isExec(t) || getFunctionContaining(t) != null) continue;
                if (currentProgram.getListing().getDefinedDataContaining(t) != null) continue;
                if (startsWithPrologue(t)) out.add(t);
            }
        }
        return out;
    }

    /** A data word mistaken for a function decodes into a bad instruction almost at once. */
    private boolean looksBroken(Function f) {
        AddressSet range = new AddressSet(f.getBody());
        range.add(f.getBody().getMaxAddress(), f.getBody().getMaxAddress().add(4));
        for (Address a : range.getAddresses(true)) {
            for (Bookmark bm : currentProgram.getBookmarkManager().getBookmarks(a, "Error")) {
                if (bm.getCategory().equals("Bad Instruction")) return true;
            }
        }
        return false;
    }

    private void discard(Function f) throws Exception {
        AddressSet body = new AddressSet(f.getBody());
        Address end = body.getMaxAddress().add(4);
        currentProgram.getFunctionManager().removeFunction(f.getEntryPoint());
        clearListing(body.getMinAddress(), end);
        for (Address a : new AddressSet(body.getMinAddress(), end).getAddresses(true)) {
            for (Bookmark bm : currentProgram.getBookmarkManager().getBookmarks(a, "Error")) {
                currentProgram.getBookmarkManager().removeBookmark(bm);
            }
        }
    }

    @Override
    protected void run() throws Exception {
        int before = currentProgram.getFunctionManager().getFunctionCount();
        for (int pass = 0; pass < 6; pass++) {
            Set<Address> todo = new LinkedHashSet<>(tailTargets());
            todo.addAll(pointerTargets());
            int made = 0;
            for (Address t : todo) {
                if (getFunctionContaining(t) != null) continue;
                if (getInstructionAt(t) == null) disassemble(t);
                Function f = getInstructionAt(t) != null ? createFunction(t, null) : null;
                if (f == null) continue;
                if (looksBroken(f)) {
                    discard(f);
                } else {
                    made++;
                }
            }
            analyzeChanges(currentProgram);
            println("C87PostAnalysis: pass " + pass + ": " + made + " new functions");
            if (made == 0) break;
        }
        println("C87PostAnalysis: functions " + before + " -> " + currentProgram.getFunctionManager().getFunctionCount());
    }
}
