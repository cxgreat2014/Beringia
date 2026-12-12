# SPDX-License-Identifier: APSL-2.0
KDIR ?= /lib/modules/$(shell uname -r)/build
# Builds beringia_xnu.ko (instance 0) and beringia_xnu1.ko (instance 1, its objects in i1/; docs/adr/0009-two-instances.md),
# each against its own instance's host module. BERINGIA_EXTRA_INSTANCES= builds instance 0 only.

all:
	$(MAKE) -C $(KDIR) M=$(CURDIR) KBUILD_EXTRA_SYMBOLS=$(CURDIR)/../host/Module.symvers modules

clean:
	$(MAKE) -C $(KDIR) M=$(CURDIR) clean
	rm -rf i[1-9]
