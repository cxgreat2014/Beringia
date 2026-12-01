# SPDX-License-Identifier: GPL-2.0-only
KDIR ?= /lib/modules/$(shell uname -r)/build
# Builds beringia_host.ko (instance 0) and beringia_host1.ko (instance 1, its objects in i1/; docs/adr/0009-two-instances.md).
# BERINGIA_EXTRA_INSTANCES= builds instance 0 only.

all:
	$(MAKE) -C $(KDIR) M=$(CURDIR) modules
	@# an export that kept its name would keep the two instances' host modules from loading side by side
	@awk '$$3 ~ /beringia_host[1-9]$$/ && $$2 !~ /^bh[1-9]_/ { print "error: " $$3 " exports " $$2 \
		" under its instance 0 name: add it to include/beringia/host.h"; bad = 1 } END { exit bad }' Module.symvers

clean:
	$(MAKE) -C $(KDIR) M=$(CURDIR) clean
	rm -rf i[1-9]
