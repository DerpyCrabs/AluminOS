# Out-of-tree DKMS Makefile for Rust Nova GPU modules (nova_core.ko + nova_drm.ko).
# Requires a host kernel built with CONFIG_RUST=y, CONFIG_DRM=y, CONFIG_HMM_MIRROR=y,
# CONFIG_RUST_DRM_GEM_SHMEM_HELPER=y and the core Nova Rust API helpers from nova.patch.

KVER ?= $(shell uname -r)
KDIR ?= /lib/modules/$(KVER)/build
LLVM ?= 1
PWD  := $(shell pwd)

.PHONY: modules clean install-dkms

modules:
	@test -f "$(KDIR)/rust/kernel.o" || { echo "Host kernel $(KVER) is not built with CONFIG_RUST=y" >&2; exit 1; }
	$(MAKE) -C "$(KDIR)" M="$(PWD)/nova-core" LLVM=$(LLVM) modules
	$(MAKE) -C "$(KDIR)" M="$(PWD)/nova-drm" KBUILD_EXTRA_SYMBOLS="$(PWD)/nova-core/Module.symvers" LLVM=$(LLVM) modules

clean:
	-$(MAKE) -C "$(KDIR)" M="$(PWD)/nova-core" clean
	-$(MAKE) -C "$(KDIR)" M="$(PWD)/nova-drm" clean
