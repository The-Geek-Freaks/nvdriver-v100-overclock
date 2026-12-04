# Out-of-tree build of the two placeholder modules:
#   make -C <kernel build tree> M=$PWD NVIDIA_PLACEHOLDER_VERSION=580.173.02 modules
# The version is what /sys/module/nvidia/version will show; use the version of
# the NVIDIA userspace libraries on the machine.
obj-m := nvidia.o nvidia_uvm.o
ccflags-y := -DNVIDIA_PLACEHOLDER_VERSION=\"$(NVIDIA_PLACEHOLDER_VERSION)\"
