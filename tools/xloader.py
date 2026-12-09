#!/usr/bin/env python3
"""Read and write the flash of the CTRL87 (or its 2.4 GHz dongle) through the NationalChip Sagitta USB boot ROM
("X-Loader", a700:0002).

Enter the loader first: hold JP1 BOOT at GND and tap RST to GND (docs/hardware.md), or use the firmware's own way in
(tools/vendor-loader.py, our firmware's `loader` command).

The protocol was reconstructed from NationalChip's bootx v1.13.9 ("nt" path) and its RAM loader
(see docs/xloader-protocol.md). It runs over the raw bulk endpoints, with no framing:

  ROM      HELLO -> HI, GO; INFO; ID; START (upload stage 1 to SRAM); BOOT
  stage 1  SPL; GET_VERSION; SPL_CONFIG; DOWNLOAD_STAGE2 (upload stage 2 to SRAM)
  stage 2  BOOT; then any number of commands, each answered by SUCC or FAIL:
           "dump <offset> <length> 8192"     -> READY, {START, data, FINSH}..., host CRC-32, SUCC
           "download <offset> <length> 8192" -> (erase) READY, {START, host data, FINSH}..., host CRC-32, SUCC

Both stages come from NationalChip's own loader (tools/fetch-sagitta-boot.py) and run from RAM.
The stage-2 commands this tool sends are dump, download and (with --reboot) reboot. download erases every 4 KiB
sector that the range touches before it programs, so write and restore only accept 4 KiB-aligned
ranges. Both modes read the range back afterwards and compare it.

Usage:
  tools/xloader.py probe                          # ROM handshake, INFO and ID only; no upload
  tools/xloader.py dump 0 0x100000 flash.bin      # upload the loader, then read flash (keyboard: 1 MiB)
  tools/xloader.py dump 0 0x40000 dongle.bin      # dongle: 256 KiB (dumped 2026-11-14)
  tools/xloader.py write 0xED000 ff-4k.bin        # erase + program (<= 4 KiB; >4 KiB spills into 0xEE000 vendor KV)
  tools/xloader.py restore flash.bin              # rewrite only the 4 KiB sectors that differ, then verify
  tools/xloader.py restore flash.bin --range 0xED000:0xEE000
  tools/xloader.py write 0x2000 fw.bin --yes --reboot   # afterwards stage 2 resets the chip (no RST tap)
  tools/xloader.py run work/fwbuild/ctrl87-probe.bin    # run our RAM probe instead of stage 2; no flash access

run uploads stage 1 unchanged and then sends a RAM image of ours (firmware/link-ram.x) in place of stage 2, to
0x20002980; stage 1 always jumps to 0x10002980 once DOWNLOAD_STAGE2 has succeeded. The image must not reach past
0x20011DB0, the end of NationalChip's own stage 2. Nothing touches the flash, so a power loss restores the device's
own firmware (the bus-powered dongle: unplug and replug).

write and restore refuse the boot area (0x0-0x2000: BINH and BENV) without --allow-boot-area,
and ask for confirmation unless --yes is given. They assume the keyboard's 1 MiB flash unless --flash-size says
otherwise; restore also refuses an image whose size differs from the flash size. On the dongle, pass
--flash-size 0x40000: a write past the real end of a SPI NOR may wrap around to offset 0.
dump has no size limit of its own. Reading past the end is harmless; on the dongle it returned the last 8 KiB block again.

Afterwards, release BOOT and tap RST (keyboard) or unplug and replug (dongle), or use --reboot. If the loader was
entered through boot mode 3 (our firmware's `loader` command, the vendor command 0xF0; docs/hardware.md) rather than
BOOT, only a successful download or a power loss clears the boot mode; after probe or dump alone, every reset returns to
the loader. The bus-powered dongle loses power when unplugged (tested 2026-11-14). The ROM answers one session per entry.
Every step is logged to work/xloader/<time>-<mode>.txt. Standard library only (Linux usbfs).
"""

import argparse
import ctypes
import datetime
import errno
import fcntl
import glob
import hashlib
import os
import struct
import sys
import time
import zlib

VID, PID = 0xA700, 0x0002
INTERFACE = 0
CHIP = "Sagitta"
BOOT_SHA256 = "f3ba1845cd21fcb6f881fd41c6f745bdfa60646c38116af5df365146d5fd7fde"
TOOB_MAGIC = 0x626F6F74
STAGE2_CHUNK = 0x10000
DUMP_EACH = 0x2000
MAX_DUMP = 0x1000000
SPL_CONFIG_BAUD = 115200  # bootx's default; the UART setting is irrelevant over USB
MAX_STAGE2_CMD = 64
# `run`: stage 1 jumps to 0x10002980 (= 0x20002980 in the data view) after DOWNLOAD_STAGE2. The mask ROM keeps data
# near 0x20023D48 while stage 1 receives; NationalChip's own stage 2 ends at 0x20011DB0 (firmware/link-ram.x).
RAM_LOAD = 0x20002980
RAM_LOAD_END = 0x20011DB0
PROBE_VID, PROBE_PID, PROBE_SERIAL = 0x1209, 0x0001, "probe"  # the keyboard's own firmware is 1209:0001 too

FLASH_SIZE = 0x100000  # the keyboard's P25Q80L; the default for write and restore
SECTOR = 0x1000  # stage 2 erases whole 4 KiB sectors (64 KiB blocks where aligned)
BOOT_AREA_END = 0x2000
ERASE_TIMEOUT_MS = 120000  # READY only comes after the whole range is erased
LAYOUTS = {  # region names for the log, per flash size
    0x100000: [  # keyboard (docs/flash-map.md)
        (0x00000, 0x01000, "bootloader BINH"),
        (0x01000, 0x02000, "bootenv BENV"),
        (0x02000, 0x78000, "bank A"),
        (0x78000, 0xEE000, "bank B"),
        (0xEE000, 0x100000, "settings/config"),
    ],
    0x40000: [  # dongle, as implied by its image 1.05 (boot area assumed to match the keyboard's)
        (0x00000, 0x01000, "bootloader BINH"),
        (0x01000, 0x02000, "bootenv BENV"),
        (0x02000, 0x20000, "bank A"),
        (0x20000, 0x3E000, "bank B"),
        (0x3E000, 0x40000, "kv store"),
    ],
}
LEAVE = "Release BOOT and tap RST (keyboard) or unplug and replug (dongle) to leave the loader."


def leave_hint(u):
    if getattr(u, "downloaded", False):
        return (LEAVE + " A download succeeded in this session, so stage 2 cleared boot mode 3: the next reset or "
                "replug boots the firmware.")
    return (LEAVE + " No download succeeded in this session: if the loader was entered through boot mode 3, resets "
            "return to the loader until a download clears the mode (a power loss clears it too).")

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEFAULT_BOOT = os.path.join(REPO, "work", "nationalchip", "sagitta_boot.bin")


class ProtocolError(Exception):
    pass


def _ioc(direction, nr, size):
    return (direction << 30) | (size << 16) | (ord("U") << 8) | nr


class BulkTransfer(ctypes.Structure):
    _fields_ = [("ep", ctypes.c_uint), ("len", ctypes.c_uint), ("timeout", ctypes.c_uint), ("data", ctypes.c_void_p)]


USBDEVFS_BULK = _ioc(3, 2, ctypes.sizeof(BulkTransfer))
USBDEVFS_CLAIMINTERFACE = _ioc(2, 15, ctypes.sizeof(ctypes.c_uint))
USBDEVFS_RELEASEINTERFACE = _ioc(2, 16, ctypes.sizeof(ctypes.c_uint))


class Log:
    def __init__(self, path):
        self.f = open(path, "w")
        print(f"Logging to {path}")

    def __call__(self, msg):
        line = f"{datetime.datetime.now().strftime('%H:%M:%S.%f')[:-3]} {msg}"
        print(line)
        self.f.write(line + "\n")
        self.f.flush()


def show(data, limit=48):
    if len(data) > limit:
        return f"{len(data)} bytes, starts {data[:16].hex(' ')}"
    text = data.decode("ascii", "replace") if all(32 <= b < 127 for b in data) else None
    return f"{data.hex(' ')}" + (f"  '{text}'" if text else "")


def find_device():
    for d in glob.glob("/sys/bus/usb/devices/*"):
        try:
            vid = int(open(f"{d}/idVendor").read(), 16)
            pid = int(open(f"{d}/idProduct").read(), 16)
        except (OSError, ValueError):
            continue
        if (vid, pid) != (VID, PID):
            continue
        ep_in = ep_out = None
        for ep in sorted(glob.glob(f"{d}/{os.path.basename(d)}:1.{INTERFACE}/ep_*")):
            if open(f"{ep}/type").read().strip() != "Bulk":
                continue
            addr = int(open(f"{ep}/bEndpointAddress").read(), 16)
            if addr & 0x80:
                ep_in = ep_in or addr
            else:
                ep_out = ep_out or addr
        if ep_in is None or ep_out is None:
            sys.exit("Bulk endpoints not found on interface 0.")
        node = f"/dev/bus/usb/{int(open(f'{d}/busnum').read()):03d}/{int(open(f'{d}/devnum').read()):03d}"
        return node, ep_in, ep_out
    sys.exit("No a700:0002 device found. Enter the loader first (BOOT held at GND, tap RST).")


class Usb:
    """Raw bulk pipe with a receive buffer, so reads need not match the device's packet boundaries."""

    def __init__(self, node, ep_in, ep_out, log):
        self.ep_in, self.ep_out, self.log = ep_in, ep_out, log
        self.rx = bytearray()
        self.fd = os.open(node, os.O_RDWR)
        fcntl.ioctl(self.fd, USBDEVFS_CLAIMINTERFACE, struct.pack("I", INTERFACE))
        self.inbuf = ctypes.create_string_buffer(0x8000)

    def close(self):
        if self.fd is None:
            return
        try:
            fcntl.ioctl(self.fd, USBDEVFS_RELEASEINTERFACE, struct.pack("I", INTERFACE))
        except OSError as e:
            if e.errno != errno.ENODEV:  # gone after a reboot
                raise
        finally:
            os.close(self.fd)
            self.fd = None

    def write(self, data, timeout_ms=5000, quiet=False):
        buf = ctypes.create_string_buffer(bytes(data), len(data))
        n = fcntl.ioctl(self.fd, USBDEVFS_BULK, BulkTransfer(self.ep_out, len(data), timeout_ms, ctypes.addressof(buf)))
        if n != len(data):
            raise ProtocolError(f"short write: {n} of {len(data)} bytes")
        if not quiet:
            self.log(f"TX {show(data)}")

    def _fill(self, timeout_ms):
        xfer = BulkTransfer(self.ep_in, len(self.inbuf), timeout_ms, ctypes.addressof(self.inbuf))
        try:
            n = fcntl.ioctl(self.fd, USBDEVFS_BULK, xfer)
        except OSError as e:
            if e.errno == errno.ETIMEDOUT:
                return 0
            raise
        self.rx += self.inbuf.raw[:n]
        return n

    def read(self, n, timeout_ms=5000, quiet=False):
        deadline = time.monotonic() + timeout_ms / 1000
        while len(self.rx) < n:
            left = int((deadline - time.monotonic()) * 1000)
            if left <= 0:
                raise ProtocolError(f"timeout waiting for {n} bytes (have {show(bytes(self.rx))})")
            self._fill(left)
        data = bytes(self.rx[:n])
        del self.rx[:n]
        if not quiet:
            self.log(f"RX {show(data)}")
        return data

    def expect(self, token, timeout_ms=5000, quiet=False):
        got = self.read(len(token), timeout_ms, quiet)
        if got != token:
            raise ProtocolError(f"expected {token!r}, got {got!r}")

    def wait_for(self, token, timeout_ms=10000):
        """Skip (and log) bytes until `token` arrives, like bootx's wait_for_str."""
        deadline = time.monotonic() + timeout_ms / 1000
        while token not in self.rx:
            left = int((deadline - time.monotonic()) * 1000)
            if left <= 0:
                raise ProtocolError(f"timeout waiting for {token!r} (have {show(bytes(self.rx))})")
            self._fill(left)
        i = self.rx.index(token)
        if i:
            self.log(f"RX (skipped) {show(bytes(self.rx[:i]))}")
        del self.rx[:i + len(token)]
        self.log(f"RX {token.decode()}")


def _fail(u, r):
    reason = ""
    if r == b"FAIL":
        try:
            n = u.read(1, 1000)[0]
            reason = u.read(n, 1000).decode("ascii", "replace")
        except ProtocolError:
            pass
    raise ProtocolError(f"command failed: {r!r} {reason}")


def result(u, timeout_ms=10000):
    r = u.read(4, timeout_ms)
    if r != b"SUCC":
        _fail(u, r)


def expect_token(u, token, timeout_ms=10000):
    """Read a 5-byte stage-2 token (READY, START, FINSH); a FAIL result in its place raises with the reason."""
    head = u.read(4, timeout_ms, quiet=True)
    if head == b"FAIL":
        _fail(u, head)
    got = head + u.read(len(token) - 4, timeout_ms, quiet=True)
    if got == b"ERROR":  # sent when programming fails; the FAIL result follows
        result(u)
    if got != token:
        raise ProtocolError(f"expected {token!r}, got {got!r}")


def stage2_command(u, line):
    cmd = line.encode()
    if len(cmd) > MAX_STAGE2_CMD:
        raise ProtocolError(f"stage-2 command too long: {line!r}")
    u.write(bytes([len(cmd)]))
    u.write(cmd)


def command(u, name):
    """ROM and stage-1 command: length byte, name, then ACK."""
    u.write(bytes([len(name)]))
    u.write(name.encode())
    u.expect(b"ACK")


def handshake(u, log, timeout_s=10):
    deadline = time.monotonic() + timeout_s
    state = 0
    while time.monotonic() < deadline:
        try:
            u.write(b"HELLO", 1000)
        except OSError as e:
            if e.errno != errno.ETIMEDOUT:
                raise
        if u._fill(500):
            data = bytes(u.rx)
            u.rx.clear()
            log(f"RX {show(data)}")
            for b in data:
                if b == b"HI"[state]:
                    if state == 1:
                        u.write(b"GO")
                        return
                    state = 1
                else:
                    state = 1 if b == ord("H") else 0
        time.sleep(0.01)
    raise ProtocolError("no HI from the ROM")


def rom_info(u, log):
    command(u, "INFO")
    if u.read(1)[0] != 4:
        raise ProtocolError("unexpected INFO length")
    info = u.read(4)
    result(u)
    log(f"ROM INFO: {info.hex(' ')} (0x{struct.unpack('<I', info)[0]:08X})")


def rom_id(u, log):
    command(u, "ID")
    name = u.read(u.read(1)[0]).rstrip(b"\0").decode("ascii", "replace")
    result(u)
    log(f"ROM ID: {name!r}")
    return name


def load_boot(path):
    blob = open(path, "rb").read()
    if hashlib.sha256(blob).hexdigest() != BOOT_SHA256:
        sys.exit(f"{path} is not the pinned Sagitta loader. Run tools/fetch-sagitta-boot.py.")
    hdr = blob[:32]
    magic, _ver, s1_len, _s1_load, _s2_load, s2_len, _s1_crc, _s2_sum = struct.unpack("<8I", hdr)
    if magic != TOOB_MAGIC or len(blob) != 32 + s1_len + s2_len:
        sys.exit("Loader container is inconsistent.")
    return hdr, blob[32:32 + s1_len], blob[32 + s1_len:]


def start_stage1(u, log, hdr, stage1):
    """Upload NationalChip's stage 1 through the ROM and bring it up to the point where it takes a stage 2."""
    command(u, "START")
    u.write(struct.pack("<II", 1, 12))
    u.expect(b"HEAD")
    u.write(hdr[8:16] + hdr[24:28])  # stage-1 length, load address, CRC-32
    u.expect(b"BODY")
    u.write(stage1, 10000)
    result(u)
    log("stage 1 uploaded")

    command(u, "BOOT")
    try:
        result(u)
    except ProtocolError as e:
        log(f"BOOT result ignored, as bootx does: {e}")
    u.wait_for(b"SPL")
    u.write(b"ACK")

    command(u, "GET_VERSION")
    if u.read(1)[0] != 4:
        raise ProtocolError("unexpected GET_VERSION length")
    log(f"stage 1 version: {u.read(4).hex(' ')}")
    result(u)

    command(u, "SPL_CONFIG")
    u.write(bytes([16]))
    u.write(struct.pack("<I", SPL_CONFIG_BAUD) + bytes(12))
    u.wait_for(b"CONFIG")
    u.write(b"OK")
    u.wait_for(b"DONE")
    result(u)


def download_stage2(u, log, load, data):
    """Stage 1's DOWNLOAD_STAGE2: store `data` at `load` (checked by a byte sum). Then stage 1 always jumps to
    0x10002980, whatever the load address (docs/xloader-protocol.md)."""
    command(u, "DOWNLOAD_STAGE2")
    u.write(struct.pack("<IIII", load, len(data), sum(data) & 0xFFFFFFFF, STAGE2_CHUNK))
    for off in range(0, len(data), STAGE2_CHUNK):
        u.expect(b"GOON", 10000)
        u.write(data[off:off + STAGE2_CHUNK], 10000, quiet=True)
        log(f"TX stage 2 [{off:#x}..{min(off + STAGE2_CHUNK, len(data)):#x})")
    result(u)


def boot_loader(u, log, hdr, stage1, stage2):
    start_stage1(u, log, hdr, stage1)
    load, length, byte_sum = struct.unpack("<III", hdr[16:24] + hdr[28:32])
    if length != len(stage2) or byte_sum != sum(stage2) & 0xFFFFFFFF:
        raise ProtocolError("stage 2 does not match the loader header")
    download_stage2(u, log, load, stage2)
    u.wait_for(b"BOOT")
    u.write(b"ACK")
    log("stage 2 running")


def check_ram_image(data):
    """A RAM image for `run`: linked for RAM_LOAD (firmware/link-ram.x) and no larger than NationalChip's stage 2."""
    if data[:4] == b"ABIN":
        raise ValueError("this is an ABIN flash image; run takes a raw RAM image (tools/build-firmware.sh probe)")
    if not data or RAM_LOAD + len(data) > RAM_LOAD_END:
        raise ValueError(f"a RAM image must be 1..{RAM_LOAD_END - RAM_LOAD:#x} bytes (load {RAM_LOAD:#x}, "
                         f"end at most {RAM_LOAD_END:#x}); this one is {len(data):#x}")


def run_ram_image(u, log, hdr, stage1, data):
    """Start a RAM image in place of stage 2. Nothing is written to flash."""
    check_ram_image(data)
    start_stage1(u, log, hdr, stage1)
    download_stage2(u, log, RAM_LOAD, data)
    log(f"RAM image stored at {RAM_LOAD:#x} ({len(data):#x} bytes, SHA-256 {hashlib.sha256(data).hexdigest()}); "
        "stage 1 jumps to it")


def wait_for_usb_device(vid, pid, seconds, serial=None):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        for dev in glob.glob("/sys/bus/usb/devices/*"):
            try:
                ids = (open(os.path.join(dev, "idVendor")).read().strip(), open(os.path.join(dev, "idProduct")).read().strip())
                if ids != (f"{vid:04x}", f"{pid:04x}"):
                    continue
                if serial is not None and open(os.path.join(dev, "serial")).read().strip() != serial:
                    continue
            except OSError:
                continue
            return os.path.basename(dev)
        time.sleep(0.1)
    return None


def read_flash(u, log, offset, length):
    stage2_command(u, f"dump {offset} {length} {DUMP_EACH}")
    expect_token(u, b"READY")
    crc = 0
    out = bytearray()
    while len(out) < length:
        n = min(DUMP_EACH, length - len(out))
        expect_token(u, b"START")
        data = u.read(n, 10000, quiet=True)
        expect_token(u, b"FINSH")
        out += data
        crc = zlib.crc32(data, crc)
        if len(out) % 0x10000 == 0 or len(out) == length:
            log(f"read {offset + len(out):#x} ({len(out):#x} / {length:#x})")
    u.write(struct.pack("<I", crc))
    result(u)
    log(f"read OK: {offset:#x}+{length:#x}, CRC-32 0x{crc:08X}")
    return bytes(out)


def download(u, log, offset, data, flash_size=FLASH_SIZE):
    """Erase the sectors under [offset, offset+len) and program `data` there (stage-2 download)."""
    check_write_range(offset, len(data), flash_size=flash_size)
    log(f"download {offset:#x}+{len(data):#x}: the device erases the range first")
    stage2_command(u, f"download {offset} {len(data)} {DUMP_EACH}")
    expect_token(u, b"READY", ERASE_TIMEOUT_MS)
    crc = 0
    for pos in range(0, len(data), DUMP_EACH):
        chunk = data[pos:pos + DUMP_EACH]
        expect_token(u, b"START")
        u.write(chunk, 10000, quiet=True)
        expect_token(u, b"FINSH")
        crc = zlib.crc32(chunk, crc)
        done = pos + len(chunk)
        if done % 0x10000 == 0 or done == len(data):
            log(f"programmed {offset + done:#x} ({done:#x} / {len(data):#x})")
    u.write(struct.pack("<I", crc))
    result(u)
    u.downloaded = True  # stage 2 wrote 0 to the boot-mode register before it answered SUCC
    log(f"download OK: {offset:#x}+{len(data):#x}, CRC-32 0x{crc:08X}")


def reboot(u, log):
    """Stage-2 `reboot` (handler 0x1000AB28, a watchdog reset). The chip resets before it answers."""
    log("reboot: stage-2 watchdog reset")
    stage2_command(u, "reboot")
    try:
        log(f"reboot answer: {u.read(4, 1000, quiet=True)!r}")
    except (ProtocolError, OSError) as e:
        log(f"no answer ({e}); expected, the chip resets")


def check_write_range(offset, length, allow_boot_area=True, flash_size=FLASH_SIZE):
    if offset % SECTOR or length % SECTOR or length <= 0:
        raise ValueError(f"{offset:#x}+{length:#x} is not 4 KiB-aligned; download would erase whole sectors")
    if offset < 0 or offset + length > flash_size:
        raise ValueError(f"{offset:#x}+{length:#x} is outside the {flash_size:#x}-byte flash (see --flash-size)")
    if offset < BOOT_AREA_END and not allow_boot_area:
        raise ValueError(f"{offset:#x}+{length:#x} touches the boot area (BINH/BENV); needs --allow-boot-area")


def regions(start, end, flash_size=FLASH_SIZE):
    layout = LAYOUTS.get(flash_size, [(0, BOOT_AREA_END, "boot area"), (BOOT_AREA_END, flash_size, "unknown layout")])
    return ", ".join(name for lo, hi, name in layout if lo < end and start < hi)


def differing_runs(current, image, base):
    """Contiguous runs of 4 KiB sectors where `current` differs from `image`, as (offset, length)."""
    runs = []
    for pos in range(0, len(image), SECTOR):
        if current[pos:pos + SECTOR] != image[pos:pos + SECTOR]:
            if runs and runs[-1][0] + runs[-1][1] == base + pos:
                runs[-1] = (runs[-1][0], runs[-1][1] + SECTOR)
            else:
                runs.append((base + pos, SECTOR))
    return runs


def verify(u, log, offset, expected):
    back = read_flash(u, log, offset, len(expected))
    if back != expected:
        bad = next(i for i in range(len(expected)) if back[i] != expected[i])
        raise ProtocolError(f"VERIFY FAILED: first difference at {offset + bad:#x}")
    log(f"verify OK: {offset:#x}..{offset + len(expected):#x} matches (SHA-256 {hashlib.sha256(back).hexdigest()})")


def write_session(u, log, offset, data, confirm, flash_size=FLASH_SIZE):
    if data[:4] == b"ABIN":
        import abin
        errs = abin.check_abin(data) + abin.check_entry(data)
        if errs:
            raise ProtocolError("refusing to flash invalid ABIN image: " + "; ".join(errs))
    span = regions(offset, offset + len(data), flash_size)
    log(f"plan: erase and program {offset:#x}..{offset + len(data):#x} ({span}; flash size {flash_size:#x})")
    if not confirm():
        raise ProtocolError("not confirmed; nothing written")
    download(u, log, offset, data, flash_size)
    verify(u, log, offset, data)


def restore_session(u, log, image, start, end, confirm, allow_boot_area=False, flash_size=FLASH_SIZE):
    """Read [start, end), rewrite only the sectors that differ from `image`, then read back and compare."""
    if len(image) != flash_size:
        raise ValueError(f"the image is {len(image):#x} bytes, not the {flash_size:#x}-byte flash (see --flash-size)")
    check_write_range(start, end - start, flash_size=flash_size)
    if flash_size == FLASH_SIZE:
        for bank in (0x2000, 0x78000):
            if start < bank + 0x40 and end > bank and image[bank:bank + 4] == b"ABIN":
                import abin
                errs = abin.check_abin(image[bank:]) + abin.check_entry(image[bank:])
                if errs:
                    raise ProtocolError(f"refusing to restore invalid ABIN at {bank:#x}: " + "; ".join(errs))
    want = image[start:end]
    current = read_flash(u, log, start, end - start)
    runs = differing_runs(current, want, start)
    if not runs:
        log("flash already matches the image; nothing to write")
        return []
    for off, length in runs:
        log(f"differs: {off:#x}..{off + length:#x} ({length // SECTOR} sectors; "
            f"{regions(off, off + length, flash_size)})")
    for off, length in runs:
        check_write_range(off, length, allow_boot_area, flash_size)
    if not confirm():
        raise ProtocolError("not confirmed; nothing written")
    for off, length in runs:
        download(u, log, off, image[off:off + length], flash_size)
    verify(u, log, start, want)
    return runs


def parse_range(s):
    lo, hi = (int(x, 0) for x in s.split(":"))
    if hi <= lo:
        raise ValueError(f"{s}: END must be above START")
    return lo, hi


def parse_flash_size(s):
    size = int(s, 0)
    if size < 2 * BOOT_AREA_END or size % SECTOR:
        raise ValueError(f"{s}: not a plausible flash size")
    return size


def ask(yes):
    if yes:
        return lambda: True
    return lambda: input("Type 'write' to erase and program these sectors: ").strip() == "write"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="mode", required=True)
    sub.add_parser("probe", help="ROM handshake, INFO and ID only")
    d = sub.add_parser("dump", help="upload the RAM loader and read flash")
    d.add_argument("offset", type=lambda s: int(s, 0))
    d.add_argument("length", type=lambda s: int(s, 0))
    d.add_argument("output")
    w = sub.add_parser("write", help="erase and program a 4 KiB-aligned range from a file, then verify")
    w.add_argument("offset", type=lambda s: int(s, 0))
    w.add_argument("input")
    r = sub.add_parser("restore", help="rewrite the sectors that differ from a whole-flash image, then verify")
    r.add_argument("image")
    r.add_argument("--range", type=parse_range, help="limit to START:END (4 KiB-aligned), default the whole flash")
    x = sub.add_parser("run", help="run a RAM image (the probe) from SRAM in place of stage 2; nothing is written "
                                   "to flash")
    x.add_argument("image", help="raw RAM image linked for 0x20002980 (tools/build-firmware.sh probe)")
    for p in (d, w, r, x):
        p.add_argument("--boot", default=DEFAULT_BOOT, help="Sagitta loader container (default: %(default)s)")
    for p in (w, r):
        p.add_argument("--allow-boot-area", action="store_true", help="allow writing 0x0-0x2000 (BINH, BENV)")
        p.add_argument("--yes", action="store_true", help="do not ask for confirmation")
        p.add_argument("--reboot", action="store_true", help="reset the chip through stage 2 when done")
        p.add_argument("--flash-size", type=parse_flash_size, default=FLASH_SIZE,
                       help="size of the device's flash (default %(default)#x, the keyboard; the dongle: 0x40000 "
                            "unless its dump shows otherwise)")
    args = ap.parse_args()

    try:
        if args.mode == "dump":
            if args.length <= 0 or args.offset < 0 or args.offset + args.length > MAX_DUMP:
                sys.exit("offset/length out of range")
        elif args.mode == "write":
            data = open(args.input, "rb").read()
            check_write_range(args.offset, len(data), args.allow_boot_area, args.flash_size)
        elif args.mode == "restore":
            image = open(args.image, "rb").read()
            if len(image) != args.flash_size:
                sys.exit(f"{args.image} is {len(image):#x} bytes, not a {args.flash_size:#x}-byte flash image "
                         "(declare the device's flash size with --flash-size)")
            start, end = args.range or (0, args.flash_size)
            check_write_range(start, end - start, flash_size=args.flash_size)
        elif args.mode == "run":
            ram_image = open(args.image, "rb").read()
            check_ram_image(ram_image)
    except ValueError as e:
        sys.exit(str(e))
    if args.mode != "probe":
        boot = load_boot(args.boot)

    node, ep_in, ep_out = find_device()
    outdir = os.path.join(REPO, "work", "xloader")
    os.makedirs(outdir, exist_ok=True)
    log = Log(os.path.join(outdir, datetime.datetime.now().strftime("%Y%m%d-%H%M%S") + f"-{args.mode}.txt"))
    log(f"Device {VID:04x}:{PID:04x} at {node}, bulk OUT 0x{ep_out:02X}, IN 0x{ep_in:02X}")
    try:
        u = Usb(node, ep_in, ep_out, log)
    except PermissionError:
        sys.exit(f"No write access to {node}. Install tools/udev/70-ctrl87-xloader.rules (tools/README.md).")
    try:
        handshake(u, log)
        rom_info(u, log)
        name = rom_id(u, log)
        if args.mode != "probe":
            if name != CHIP:
                raise ProtocolError(f"ROM reports {name!r}, not {CHIP!r}; refusing to upload the loader")
        if args.mode == "run":
            run_ram_image(u, log, boot[0], boot[1], ram_image)
            u.close()
            dev = wait_for_usb_device(PROBE_VID, PROBE_PID, 10, PROBE_SERIAL)
            if dev:
                log(f"{PROBE_VID:04x}:{PROBE_PID:04x} serial {PROBE_SERIAL!r} enumerated at {dev}: talk to it with "
                    f"tools/c87-console.py --serial {PROBE_SERIAL}")
            else:
                log(f"{PROBE_VID:04x}:{PROBE_PID:04x} serial {PROBE_SERIAL!r} did not appear within 10 s "
                    "(see journalctl -k)")
            log("The image runs from SRAM only. A power loss ends it: unplug and replug (dongle), or tap RST "
                "(keyboard; boot mode 3 is still set if the loader was entered through it, so the ROM loader returns).")
            return
        if args.mode != "probe":
            boot_loader(u, log, *boot)
        if args.mode == "dump":
            data = read_flash(u, log, args.offset, args.length)
            with open(args.output, "wb") as f:
                f.write(data)
            log(f"dump OK: {args.output} ({len(data)} bytes, SHA-256 {hashlib.sha256(data).hexdigest()})")
        elif args.mode == "write":
            write_session(u, log, args.offset, data, ask(args.yes), args.flash_size)
        elif args.mode == "restore":
            runs = restore_session(u, log, image, start, end, ask(args.yes), args.allow_boot_area, args.flash_size)
            if not runs and args.reboot:
                log("note: nothing was written, so stage 2 did not clear the boot mode; if the loader was entered "
                    "through boot mode 3, the reset below returns to the loader")
        if getattr(args, "reboot", False):
            reboot(u, log)
            log("Done; the chip was reset (release BOOT first if it is held).")
            return
    except (ProtocolError, OSError, ValueError) as e:
        log(f"STOPPED: {e}")
        log(leave_hint(u))
        sys.exit(1)
    finally:
        u.close()
    log("Done. " + leave_hint(u))


if __name__ == "__main__":
    main()
