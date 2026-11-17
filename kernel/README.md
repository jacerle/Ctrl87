# Linux kernel driver: battery level of the CTRL87 (`hid-rdmctmzt`)

A HID driver for the vendor ID `0x36B0` (USB manufacturer string `RDMCTMZT`): the 2.4 GHz dongle `36b0:2002` and the
keyboard's vendor firmware over USB, `36b0:2009`. On the interface with the raw-HID collection (usage page `0xFF60`,
usage `0x61`) it asks the keyboard for its battery once a minute, with the vendor web driver's query `AA 10`, `AA 30`,
`AA 11` ([docs/hardware.md](../docs/hardware.md#battery-status-to-the-host-vendor-command-aa-30-static-2026-11-17)),
and, once the keyboard has answered, registers a `power_supply` (`rdmctmzt-<hid device>-battery`: present, status,
capacity, scope device, model name). UPower and the desktop pick it up from there: UPower 1.91 ignores a device-scope
battery whose `capacity` cannot be read when it appears, hence the registration after the first answer (as
`hid-logitech-hidpp`). The other interfaces work as with `hid-generic`. A link change reported by the dongle (`AA D0`)
triggers a query at once.

Checked on 2026-11-17 with vendor fw 1.13 over USB and with our firmware M3 0.24 over the radio (UPower lists the
keyboard's battery in both cases). Vendor 1.13 in 2.4 GHz mode did not answer, but at that time the dongle forwarded
no answer at all, ours neither, until it was replugged ([analysis-log.md](../docs/analysis-log.md)); not tried since.
The goal is to submit it upstream (linux-input), so that owners of the keyboard need no extra software.

## Build and load (out of tree)

Needs `kernel-devel` for the running kernel.

```sh
make -C kernel
sudo insmod kernel/hid-rdmctmzt.ko     # the hid core moves the devices over from hid-generic
ls /sys/class/power_supply/            # rdmctmzt-0003:36B0:2002.*-battery
upower -d                              # the keyboard's battery
sudo rmmod hid-rdmctmzt                # back to hid-generic
```

With Secure Boot the kernel only loads signed modules (`/sys/module/module/parameters/sig_enforce` = `Y`). Sign the
module with a key enrolled as a Machine Owner Key (one-time: create the key, `sudo mokutil --import <key>.der`, reboot
and enroll it in MokManager):

```sh
/usr/src/kernels/$(uname -r)/scripts/sign-file sha256 <key>.priv <key>.der kernel/hid-rdmctmzt.ko
```

`tools/vendor-battery.py` sends the same query from user space (hidraw), to check the protocol without the driver.
