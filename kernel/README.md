# Linux kernel driver: battery level of the CTRL87 (`hid-rdmctmzt`)

A HID driver for the vendor ID `0x36B0` (USB manufacturer string `RDMCTMZT`): the 2.4 GHz dongle `36b0:2002` and the
keyboard's vendor firmware over USB, `36b0:2009`. On the interface with the raw-HID collection (usage page `0xFF60`,
usage `0x61`) it asks the keyboard for its battery once a minute, with the vendor web driver's query `AA 10`, `AA 30`,
`AA 11` ([docs/hardware.md](../docs/hardware.md#battery-status-to-the-host-vendor-command-aa-30-static-2026-11-17)),
and, once the keyboard has answered, registers a `power_supply` (`rdmctmzt-<product ID>-<USB serial>-battery`, e.g.
`rdmctmzt-2002-199712170414-battery` for the dongle; after the HID device if there is no serial: present, status,
capacity, scope device, model name, manufacturer). UPower and the desktop pick it up from there: UPower 1.91 ignores a device-scope
battery whose `capacity` cannot be read when it appears, hence the registration after the first answer (as
`hid-logitech-hidpp`). The other interfaces work as with `hid-generic`. A link change reported by the dongle (`AA D0`)
triggers a query at once.

**Link status (`wireless_status`):** on the dongle each poll first asks `AA D0` (the dongle answers it itself; byte 13
`02` = no radio link) and the driver also reads the dongle's own `AA D0` on each link change. Any other value is not
proof of a link: on dongle firmware `0x0102` a dongle powered up without the keyboard reports `00` and keeps it when the
keyboard later connects ([analysis-log.md](../docs/analysis-log.md), 2026-11-18). Firmware `0x0105` maps the state
differently (static analysis: connected → `04`; hardware.md); the driver does not depend on the mapping, as only `02`
rules out a link. So the driver sets the USB interface attribute `wireless_status` (the attribute
`hid-logitech-hidpp`, `hid-corsair-void` and `hid-steelseries-arctis` also set) to `connected` only once the keyboard
answers (even a refusal), and to `disconnected` when byte 13 is `02`, on the first unanswered poll before any
connection, or after 3 polls in a row without any answer once connected (resetting to `NA` on driver unbind). UPower
removes the battery while `disconnected` and adds it back on `connected`.

**Polling & PM:** once a minute (`system_dfl_wq`) after a battery status; 5 s after a poll without one; the battery is
marked not present only after 3 such polls in a row (one lost answer does not hide it), or at once when the dongle
reports no link. A link status that never arrived (no `AA D0` answer yet, at probe or after `reset_resume`) counts as
a lost answer, not as no link. While the dongle's link byte is not `02` but the keyboard does
not answer, every 10 s, since the dongle sends no `AA D0` when the keyboard then connects. While it reports no link,
once a minute (its own `AA D0` wakes the driver). Each command waits interruptibly for at most 1 s; `get_property` only
reads cached values. System suspend cancels the poll and wakes any in-flight wait; resume (`reset_resume` included)
polls immediately.

Checked on 2026-11-17 with vendor fw 1.13 over USB and over the radio, and with our firmware M3 0.24 over the radio;
`wireless_status` on 2026-11-18 with M3 0.35 (Fn+5 → `disconnected`, battery gone from UPower; Fn+4 → `connected`,
battery back); the retries and the link rules on 2026-11-18 with a `/dev/uhid` fake keyboard and on the hardware
(power switch, dongle replugged with the keyboard off).
The goal is to submit it upstream (linux-input), so that owners of the keyboard need no extra software.

**UPower and the shared serial number:** the keyboard and the dongle report the same USB serial (`199712170414`), and
UPower hides one of two batteries with the same serial. A dongle battery hidden while the keyboard was on USB does not
come back in UPower 1.91.5 ([upower#326](https://gitlab.freedesktop.org/upower/upower/-/issues/326)) until the driver
is reloaded or the dongle replugged. With `wireless_status` the dongle's battery is gone from UPower while the keyboard
is on USB, so it is not hidden as a duplicate.

**Dongle `0x0102` hang:** a USB reset (a PC restart, `usbreset`) while the dongle holds an unread report on its
interface 1 (its `AA D0` link status after the keyboard connects, sleeps or changes mode) stops that interface until
the dongle loses power: keys still work, but no answer reaches the host. Replug the dongle. While this driver is loaded
it reads the interface all the time, and a reset did no harm (2026-11-17), but loading it at boot does not always
prevent the hang: at a boot on 2026-11-22 `hid-generic` held the dongle for 5 s first, and interface 1 was hung
([analysis-log.md](../docs/analysis-log.md)).

## Build and load (out of tree)

Needs `kernel-devel` for the running kernel.

The battery is named after the USB product ID and serial (as `hid-asus` names its battery after the serial), not
after the HID device (`rdmctmzt-0003:36B0:2002.000C-battery`), whose number grows with each replug and driver
reload. UPower's object path then stays the same, so desktop tools that keep settings per path (the Bluetooth Battery
Meter extension) do not gain a new entry each time; the product ID is in the name because the keyboard and the dongle
share a serial. (Until 2026-11-22 this was a local-only patch.) For UPower to type the battery `keyboard`, install
`tools/udev/70-ctrl87-input.hwdb` (the split-off "System Control" input otherwise counts as a joystick).

```sh
make -C kernel
sudo insmod kernel/hid-rdmctmzt.ko     # the hid core moves the devices over from hid-generic
ls /sys/class/power_supply/            # rdmctmzt-2002-199712170414-battery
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

## Load at boot on an rpm-ostree host (Bazzite)

`/usr/lib/modules` is read-only there. The signed `.ko` goes to `/var/lib/hid-rdmctmzt/<kernel release>/`, and
`hid-rdmctmzt-load.service` (in `/etc/systemd/system/`) runs `insmod` on the one for the running kernel (`%v`) at boot:

```sh
make -C kernel                                       # then sign it as above
sudo kernel/install-module.sh --now                  # install, enable the service, rmmod + insmod now
```

The script labels `/var/lib/hid-rdmctmzt` `modules_object_t` (as `/usr/lib/modules`, `semanage fcontext`) so the
service may load from it under SELinux. Nothing is layered, so base-image updates are never blocked. After a kernel
update the service is skipped (no module for the new kernel) and the devices fall back to `hid-generic` until the
module is rebuilt, signed and installed again with the same two commands. `kernel-devel` for the new kernel is part
of the Bazzite image.

Until 2026-11-22 the module was layered as an RPM that required `kernel-uname-r` = its vermagic; the next base image
with a new kernel then failed to depsolve (`nothing provides kernel-uname-r = …`), which blocked `uupd`.
