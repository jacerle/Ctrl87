#!/usr/bin/env python3
"""Unit tests for tools/check-xip.py (XIP call and .rodata reference checks)."""
import importlib.util
import os
import tempfile
import unittest

_SPEC = importlib.util.spec_from_file_location(
    "check_xip", os.path.join(os.path.dirname(os.path.abspath(__file__)), "check-xip.py")
)
check_xip = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(check_xip)


def write_fixture(tmpdir, nm_text, asm_text):
    nm_path = os.path.join(tmpdir, "fw.nm")
    asm_path = os.path.join(tmpdir, "fw.asm")
    with open(nm_path, "w") as f:
        f.write(nm_text)
    with open(asm_path, "w") as f:
        f.write(asm_text)
    return asm_path, nm_path


BASE_NM = """\
13010000 A __xip_start
13012000 A __xip_rodata_start
13014000 A __xip_end
30002100 00000010 T _trap
30002110 00000020 T ctrl87_fw::xip::early_start
30002130 00000020 T ctrl87_fw::xip::image_in_window
30002150 00000020 T ctrl87_fw::flash::read_raw
30002170 00000020 T ctrl87_fw::flash::command_read
30002190 00000020 T ctrl87_fw::xip::probe_sram
13010100 00000010 t cold_xip_fn
"""

BASE_ASM = """\
30002100 <_trap>:
30002100:       ret

30002110 <ctrl87_fw::xip::early_start>:
30002110:       lui     a0, 0x13010
30002114:       addi    a0, a0, 0
30002118:       lui     a1, 0x13014
3000211c:       addi    a1, a1, 0
30002120:       jal     0x30002130
30002124:       ret

30002130 <ctrl87_fw::xip::image_in_window>:
30002130:       lui     a0, 0x13002
30002134:       lw      a1, 0x0(a0)
30002138:       ret

30002150 <ctrl87_fw::flash::read_raw>:
30002150:       lui     a0, 0x13000
30002154:       lw      a1, 0x40(a0)
30002158:       ret

30002170 <ctrl87_fw::flash::command_read>:
30002170:       ret

30002190 <ctrl87_fw::xip::probe_sram>:
30002190:       ret

13010100 <cold_xip_fn>:
13010100:       ret
"""


class CheckXipTest(unittest.TestCase):
    def test_clean_fixture_passes(self):
        with tempfile.TemporaryDirectory() as d:
            asm, nm = write_fixture(d, BASE_NM, BASE_ASM)
            errors, _, _, _, _, ro_bytes = check_xip.analyze(asm, nm)
            self.assertEqual(errors, [])
            self.assertEqual(ro_bytes, 0x2000)

    def test_rejects_xip_code_call(self):
        asm_text = BASE_ASM.replace(
            "30002170 <ctrl87_fw::flash::command_read>:\n30002170:       ret",
            "30002170 <ctrl87_fw::flash::command_read>:\n30002170:       jal     0x13010100",
        )
        with tempfile.TemporaryDirectory() as d:
            asm, nm = write_fixture(d, BASE_NM, asm_text)
            errors, _, _, _, _, _ = check_xip.analyze(asm, nm)
            self.assertTrue(any("reaches XIP code" in e for e in errors), errors)

    def test_rejects_xip_rodata_load(self):
        asm_text = BASE_ASM.replace(
            "30002170 <ctrl87_fw::flash::command_read>:\n30002170:       ret",
            "30002170 <ctrl87_fw::flash::command_read>:\n30002170:       lui     a0, 0x13012\n30002174:       lw      a0, 0x10(a0)\n30002178:       ret",
        )
        with tempfile.TemporaryDirectory() as d:
            asm, nm = write_fixture(d, BASE_NM, asm_text)
            errors, _, _, _, _, _ = check_xip.analyze(asm, nm)
            self.assertTrue(any("accesses XIP data (load) 0x13012010" in e for e in errors), errors)

    def test_rejects_xip_rodata_ptr_with_distinct_rd(self):
        asm_text = BASE_ASM.replace(
            "30002170 <ctrl87_fw::flash::command_read>:\n30002170:       ret",
            "30002170 <ctrl87_fw::flash::command_read>:\n30002170:       lui     a1, 0x13012\n30002174:       addi    a0, a1, 0x20\n30002178:       ret",
        )
        with tempfile.TemporaryDirectory() as d:
            asm, nm = write_fixture(d, BASE_NM, asm_text)
            errors, _, _, _, _, _ = check_xip.analyze(asm, nm)
            self.assertTrue(any("accesses XIP data (ptr) 0x13012020" in e for e in errors), errors)

    def test_rejects_xip_rodata_page_aligned_add(self):
        asm_text = BASE_ASM.replace(
            "30002170 <ctrl87_fw::flash::command_read>:\n30002170:       ret",
            "30002170 <ctrl87_fw::flash::command_read>:\n30002170:       lui     a1, 0x13012\n30002174:       add     a0, a1, a2\n30002178:       ret",
        )
        with tempfile.TemporaryDirectory() as d:
            asm, nm = write_fixture(d, BASE_NM, asm_text)
            errors, _, _, _, _, _ = check_xip.analyze(asm, nm)
            self.assertTrue(any("accesses XIP data (hi) 0x13012000" in e for e in errors), errors)

    def test_rejects_probe_sram_in_xip(self):
        nm_text = BASE_NM.replace("30002190 00000020 T ctrl87_fw::xip::probe_sram", "13010120 00000020 t ctrl87_fw::xip::probe_sram")
        asm_text = BASE_ASM.replace("30002190 <ctrl87_fw::xip::probe_sram>:\n30002190:", "13010120 <ctrl87_fw::xip::probe_sram>:\n13010120:")
        with tempfile.TemporaryDirectory() as d:
            asm, nm = write_fixture(d, nm_text, asm_text)
            errors, _, _, _, _, _ = check_xip.analyze(asm, nm)
            self.assertTrue(any("probe_sram must be in SRAM" in e for e in errors), errors)


if __name__ == "__main__":
    unittest.main()
