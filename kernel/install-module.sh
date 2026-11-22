#!/bin/sh
# Install the signed kernel/hid-rdmctmzt.ko as /var/lib/hid-rdmctmzt/<its kernel release>/hid-rdmctmzt.ko and enable
# hid-rdmctmzt-load.service, which loads it at boot. Run as root after `make` and signing (kernel/README.md).
# Usage: sudo kernel/install-module.sh [--now]   (--now also replaces the loaded module: rmmod + insmod)
set -eu
cd "$(dirname "$0")"
ko=hid-rdmctmzt.ko
dir=/var/lib/hid-rdmctmzt
kver=$(modinfo -F vermagic "$ko" | cut -d' ' -f1)
modinfo -F signer "$ko" | grep -q . || { echo "$ko is not signed" >&2; exit 1; }

# SELinux: label the directory like /usr/lib/modules (modules_object_t), so the boot service may load from it
semanage fcontext -l | grep -qF "$dir(" || semanage fcontext -a -t modules_object_t "$dir(/.*)?"
install -D -m 0644 "$ko" "$dir/$kver/$ko"
restorecon -R "$dir"

install -m 0644 hid-rdmctmzt-load.service /etc/systemd/system/
systemctl daemon-reload
systemctl enable hid-rdmctmzt-load.service

if [ "${1-}" = --now ]; then
	[ "$kver" = "$(uname -r)" ] || { echo "$ko is for $kver, not the running $(uname -r)" >&2; exit 1; }
	if [ -e /sys/module/hid_rdmctmzt ]; then rmmod hid_rdmctmzt; fi
	insmod "$dir/$kver/$ko"
fi
echo "installed $dir/$kver/$ko ($(sha256sum "$dir/$kver/$ko" | cut -c1-16)…)"
