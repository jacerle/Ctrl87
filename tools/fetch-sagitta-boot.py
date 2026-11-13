#!/usr/bin/env python3
"""Fetch NationalChip's bootx v1.13.9 and extract its Sagitta RAM loader ("sagitta_boot").

bootx is NationalChip's public flash tool (Windows build, published on their share
http://yun.nationalchip.com:10000/l/IF2mba). It embeds a two-stage RAM loader for the Sagitta
chips in a 32-byte "toob" container. tools/xloader.py uploads that loader to the CTRL87's
USB boot ROM to read and write the flash.

Vendor files stay in git-ignored work/nationalchip/. Both the zip and the extracted loader are
pinned by SHA-256. Standard library only.
"""

import hashlib
import io
import os
import struct
import sys
import urllib.request
import zipfile
import zlib

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(REPO, "work", "nationalchip")
ZIP_URL = ("http://yun.nationalchip.com:10081/v2/delivery/data/"
           "a4362858e3184d6fa48f303a1262de74/bootx_v1.13.9.zip")
ZIP_NAME = "bootx_v1.13.9.zip"
ZIP_SHA256 = "f7343264fbb5406f9e54a88c43f62c52efc64ddbbb48720e8ffd100bd5a54ca9"
EXE_IN_ZIP = "bootx_v1.13.9/bootx.exe"
BOOT_NAME = "sagitta_boot.bin"
BOOT_SHA256 = "f3ba1845cd21fcb6f881fd41c6f745bdfa60646c38116af5df365146d5fd7fde"
TOOB_MAGIC = 0x626F6F74


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def get_zip():
    path = os.path.join(OUT, ZIP_NAME)
    if not os.path.exists(path):
        print(f"Downloading {ZIP_URL}")
        with urllib.request.urlopen(ZIP_URL, timeout=120) as r:
            data = r.read()
        with open(path, "wb") as f:
            f.write(data)
    data = open(path, "rb").read()
    if sha256(data) != ZIP_SHA256:
        sys.exit(f"SHA-256 mismatch for {path}. NationalChip may have replaced the file.")
    return data


def find_containers(exe):
    """Yield (offset, blob) for every self-consistent toob container in the executable."""
    pos = exe.find(b"toob")
    while pos != -1:
        if pos + 32 <= len(exe):
            magic, _ver, s1_len, _s1_load, _s2_load, s2_len, s1_crc, s2_sum = struct.unpack_from("<8I", exe, pos)
            end = pos + 32 + s1_len + s2_len
            if magic == TOOB_MAGIC and 0 < s1_len < 0x100000 and 0 < s2_len < 0x100000 and end <= len(exe):
                s1 = exe[pos + 32:pos + 32 + s1_len]
                s2 = exe[pos + 32 + s1_len:end]
                if zlib.crc32(s1) == s1_crc and sum(s2) & 0xFFFFFFFF == s2_sum:
                    yield pos, exe[pos:end]
        pos = exe.find(b"toob", pos + 1)


def main():
    os.makedirs(OUT, exist_ok=True)
    exe = zipfile.ZipFile(io.BytesIO(get_zip())).read(EXE_IN_ZIP)
    for off, blob in find_containers(exe):
        if sha256(blob) == BOOT_SHA256:
            path = os.path.join(OUT, BOOT_NAME)
            with open(path, "wb") as f:
                f.write(blob)
            print(f"OK  {BOOT_NAME} ({len(blob)} bytes, exe offset 0x{off:X})  ->  {path}")
            return
    sys.exit("The pinned Sagitta loader was not found in bootx.exe.")


if __name__ == "__main__":
    main()
