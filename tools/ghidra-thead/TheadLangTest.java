// Emulates single instructions in the language under test and compares with expected results.
// Used by tools/ghidra-thead/test_lang.py; not meant to be run by hand.
// Args: <vectors.txt> <results.txt>
// Vector line: word(hex) | expected disassembly | inits | expects
//   inits/expects: comma-separated  reg=hex  or  m<addr>=<hex bytes>  (empty: disassembly check only)
// @category CTRL87
import ghidra.app.emulator.EmulatorHelper;
import ghidra.app.script.GhidraScript;
import ghidra.program.model.address.Address;
import ghidra.program.model.listing.Instruction;
import java.io.PrintWriter;
import java.math.BigInteger;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.HexFormat;

public class TheadLangTest extends GhidraScript {
    static final long CODE = 0x100;

    @Override
    protected void run() throws Exception {
        String[] a = getScriptArgs();
        int pass = 0, fail = 0;
        try (PrintWriter w = new PrintWriter(a[1], "UTF-8")) {
            for (String line : Files.readAllLines(Path.of(a[0]))) {
                if (line.isBlank()) continue;
                String[] f = line.split("\\|", -1);
                long word = Long.parseLong(f[0].trim(), 16);
                Address pc = toAddr(CODE);
                clearListing(pc, pc.add(3));
                byte[] b = {(byte) word, (byte) (word >> 8), (byte) (word >> 16), (byte) (word >> 24)};
                setBytes(pc, b);
                disassemble(pc);
                Instruction ins = getInstructionAt(pc);
                String text = ins == null ? "<none>" : ins.toString();
                String err = "";
                if (!norm(text).equals(norm(f[1]))) err += " disasm '" + text + "' != '" + f[1].trim() + "';";
                if (ins != null && !f[3].isBlank()) {
                    EmulatorHelper emu = new EmulatorHelper(currentProgram);
                    try {
                        for (String kv : f[2].split(",")) apply(emu, kv.trim());
                        emu.writeRegister(emu.getPCRegister(), BigInteger.valueOf(CODE));
                        if (!emu.step(monitor)) err += " step failed: " + emu.getLastError() + ";";
                        for (String kv : f[3].split(",")) err += check(emu, kv.trim());
                    } finally {
                        emu.dispose();
                    }
                }
                if (err.isEmpty()) pass++; else fail++;
                w.printf("%s %08x %-40s%s%n", err.isEmpty() ? "PASS" : "FAIL", word, text, err);
            }
            w.printf("TOTAL pass=%d fail=%d%n", pass, fail);
        }
    }

    static String norm(String s) {
        // Ghidra prints immediates in hex; the vectors use decimal. Compare both as decimal.
        StringBuilder out = new StringBuilder();
        for (String tok : s.trim().replace(" ", ",").split("(?=[,()])|(?<=[,()])")) {
            String t = tok.trim();
            if (t.matches("-?0x[0-9a-fA-F]+")) {
                boolean neg = t.startsWith("-");
                long v = Long.parseLong(t.replace("-", "").substring(2), 16);
                t = Long.toString(neg ? -v : v);
            }
            out.append(t);
        }
        return out.toString().replace(",,", ",");
    }

    void apply(EmulatorHelper emu, String kv) throws Exception {
        if (kv.isEmpty()) return;
        String[] p = kv.split("=");
        if (p[0].startsWith("m")) {
            emu.writeMemory(toAddr(Long.parseLong(p[0].substring(1), 16)), HexFormat.of().parseHex(p[1]));
        } else {
            emu.writeRegister(p[0], new BigInteger(p[1], 16));
        }
    }

    String check(EmulatorHelper emu, String kv) throws Exception {
        if (kv.isEmpty()) return "";
        String[] p = kv.split("=");
        if (p[0].startsWith("m")) {
            byte[] want = HexFormat.of().parseHex(p[1]);
            byte[] got = emu.readMemory(toAddr(Long.parseLong(p[0].substring(1), 16)), want.length);
            String g = HexFormat.of().formatHex(got);
            return g.equals(p[1]) ? "" : " " + p[0] + "=" + g + " want " + p[1] + ";";
        }
        BigInteger got = emu.readRegister(p[0]);
        BigInteger want = new BigInteger(p[1], 16);
        return got.equals(want) ? "" : " " + p[0] + "=" + got.toString(16) + " want " + p[1] + ";";
    }
}
