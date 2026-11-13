#!/usr/bin/env python3
"""Read the CTRL87 flash through the NationalChip Sagitta USB boot ROM ("X-Loader", a700:0002).

Enter the loader first: hold JP1 BOOT at GND and tap RST to GND (docs/hardware.md).

The protocol was reconstructed from NationalChip's bootx v1.13.9 ("nt" path; see
docs/xloader-protocol.md). It runs over the raw bulk endpoints, with no framing:

  ROM      HELLO -> HI, GO; INFO; ID; START (upload stage 1 to SRAM); BOOT
  stage 1  SPL; GET_VERSION; SPL_CONFIG; DOWNLOAD_STAGE2 (upload stage 2 to SRAM)
  stage 2  BOOT; "dump <offset> <length> 8192" -> READY, {START, data, FINSH}..., CRC-32, SUCC

Both stages come from NationalChip's own loader (tools/fetch-sagitta-boot.py) and run from RAM.
This tool only ever sends the commands above. It never sends a stage-2 download, erase, flash,
otp or reboot command, so flash is only read.

Usage:
  tools/xloader-dump.py probe                          # ROM handshake, INFO and ID only; no upload
  tools/xloader-dump.py dump 0 0x100000 flash.bin      # upload the loader, then read flash

Afterwards, release BOOT and tap RST to return to the keyboard firmware.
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
        try:
            fcntl.ioctl(self.fd, USBDEVFS_RELEASEINTERFACE, struct.pack("I", INTERFACE))
        finally:
            os.close(self.fd)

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


def result(u, timeout_ms=10000):
    r = u.read(4, timeout_ms)
    if r == b"SUCC":
        return
    reason = ""
    if r == b"FAIL":
        try:
            n = u.read(1, 1000)[0]
            reason = u.read(n, 1000).decode("ascii", "replace")
        except ProtocolError:
            pass
    raise ProtocolError(f"command failed: {r!r} {reason}")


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


def boot_loader(u, log, hdr, stage1, stage2):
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

    command(u, "DOWNLOAD_STAGE2")
    u.write(hdr[16:24] + hdr[28:32] + struct.pack("<I", STAGE2_CHUNK))  # load address, length, byte sum, chunk
    for off in range(0, len(stage2), STAGE2_CHUNK):
        u.expect(b"GOON", 10000)
        u.write(stage2[off:off + STAGE2_CHUNK], 10000, quiet=True)
        log(f"TX stage 2 [{off:#x}..{min(off + STAGE2_CHUNK, len(stage2)):#x})")
    result(u)
    u.wait_for(b"BOOT")
    u.write(b"ACK")
    log("stage 2 running")


def dump(u, log, offset, length, path):
    cmd = f"dump {offset} {length} {DUMP_EACH}".encode()
    u.write(bytes([len(cmd)]))
    u.write(cmd)
    u.expect(b"READY", 10000)
    crc = 0
    done = 0
    with open(path, "wb") as f:
        while done < length:
            n = min(DUMP_EACH, length - done)
            u.expect(b"START", 10000, quiet=True)
            data = u.read(n, 10000, quiet=True)
            u.expect(b"FINSH", 10000, quiet=True)
            f.write(data)
            crc = zlib.crc32(data, crc)
            done += n
            if done % 0x10000 == 0 or done == length:
                log(f"read {done:#x} / {length:#x}")
    u.write(struct.pack("<I", crc))
    result(u)
    log(f"dump OK: {path} ({length} bytes, CRC-32 0x{crc:08X}, SHA-256 {hashlib.sha256(open(path, 'rb').read()).hexdigest()})")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="mode", required=True)
    sub.add_parser("probe", help="ROM handshake, INFO and ID only")
    d = sub.add_parser("dump", help="upload the RAM loader and read flash")
    d.add_argument("offset", type=lambda s: int(s, 0))
    d.add_argument("length", type=lambda s: int(s, 0))
    d.add_argument("output")
    d.add_argument("--boot", default=DEFAULT_BOOT, help="Sagitta loader container (default: %(default)s)")
    args = ap.parse_args()

    if args.mode == "dump":
        if args.length <= 0 or args.offset < 0 or args.offset + args.length > MAX_DUMP:
            sys.exit("offset/length out of range")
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
        if args.mode == "dump":
            if name != CHIP:
                raise ProtocolError(f"ROM reports {name!r}, not {CHIP!r}; refusing to upload the loader")
            boot_loader(u, log, *boot)
            dump(u, log, args.offset, args.length, args.output)
    except (ProtocolError, OSError) as e:
        log(f"STOPPED: {e}")
        log("Release BOOT and tap RST to return to the keyboard firmware.")
        sys.exit(1)
    finally:
        u.close()
    log("Done. Release BOOT and tap RST to return to the keyboard firmware.")


if __name__ == "__main__":
    main()
