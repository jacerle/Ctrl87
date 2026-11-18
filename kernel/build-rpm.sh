#!/bin/sh
# Package the signed kernel/hid-rdmctmzt.ko as an RPM for `rpm-ostree install` (rpmbuild runs in a Fedora container).
# Usage: kernel/build-rpm.sh   -> work/kmod-rpm/kmod-hid-rdmctmzt-*.x86_64.rpm
set -eu
cd "$(dirname "$0")/.."
ko=kernel/hid-rdmctmzt.ko
kver=$(modinfo -F vermagic "$ko" | cut -d' ' -f1)
modinfo -F signer "$ko" | grep -q . || { echo "$ko is not signed" >&2; exit 1; }
gitrev=$(git rev-parse --short HEAD)
mkdir -p work/kmod-rpm
podman run --rm --security-opt label=disable -v "$PWD:/src" -w /src registry.fedoraproject.org/fedora-minimal:latest \
	sh -c "dnf -y -q install rpm-build >/dev/null && rpmbuild -bb kernel/kmod-hid-rdmctmzt.spec \
		--define '_topdir /tmp/rpm' --define '_rpmdir /src/work/kmod-rpm' --define '_build_name_fmt %%{NAME}-%%{VERSION}-%%{RELEASE}.%%{ARCH}.rpm' \
		--define 'kver $kver' --define 'ko /src/$ko' --define 'gitrev $gitrev'"
ls work/kmod-rpm/
