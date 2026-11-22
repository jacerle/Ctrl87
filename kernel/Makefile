# Out-of-tree build of hid-rdmctmzt against the running kernel: `make`, then `sudo insmod hid-rdmctmzt.ko`.
# The module is built from hid-rdmctmzt-local.c: hid-rdmctmzt.c (the upstream source) with local-stable-name.patch
# applied (git apply: the host has no `patch`).
obj-m := hid-rdmctmzt.o
hid-rdmctmzt-y := hid-rdmctmzt-local.o

KDIR ?= /lib/modules/$(shell uname -r)/build

all:
	cp hid-rdmctmzt.c hid-rdmctmzt-local.c && git apply local-stable-name.patch
	$(MAKE) -C $(KDIR) M=$(CURDIR) modules

clean:
	$(MAKE) -C $(KDIR) M=$(CURDIR) clean
	rm -f hid-rdmctmzt-local.c
