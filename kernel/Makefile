# Out-of-tree build of hid-rdmctmzt against the running kernel: `make`, then `sudo insmod hid-rdmctmzt.ko`.
obj-m := hid-rdmctmzt.o

KDIR ?= /lib/modules/$(shell uname -r)/build

all:
	$(MAKE) -C $(KDIR) M=$(CURDIR) modules

clean:
	$(MAKE) -C $(KDIR) M=$(CURDIR) clean
