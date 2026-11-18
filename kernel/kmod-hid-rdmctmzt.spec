# Binary package of the already built and MOK-signed hid-rdmctmzt.ko for one kernel, to layer with rpm-ostree
# (`kernel/build-rpm.sh`). Defines: kver (kernel release), ko (path to the signed module), gitrev.

# The module is signed: no strip, no debuginfo, no other post-install processing of the file.
%global debug_package %{nil}
%global __os_install_post %{nil}

Name:           kmod-hid-rdmctmzt
Version:        0.1
Release:        1.git%{gitrev}
Summary:        HID driver for RDMCTMZT keyboards (CTRL87): battery level, for kernel %{kver}
License:        GPL-2.0-only
ExclusiveArch:  x86_64
Requires:       kernel-uname-r = %{kver}
Requires(post): /usr/sbin/depmod
Requires(postun): /usr/sbin/depmod

%description
hid-rdmctmzt reports the battery of the CTRL87 keyboard (USB 36b0:2002 dongle, 36b0:2009 wired) as a power_supply
for UPower. Built out of tree and signed with the owner's Machine Owner Key; only for kernel %{kver}.

%install
install -D -m 0644 %{ko} %{buildroot}/usr/lib/modules/%{kver}/extra/hid-rdmctmzt/hid-rdmctmzt.ko

%post
/usr/sbin/depmod -a %{kver} || :

%postun
/usr/sbin/depmod -a %{kver} || :

%files
/usr/lib/modules/%{kver}/extra/hid-rdmctmzt/
