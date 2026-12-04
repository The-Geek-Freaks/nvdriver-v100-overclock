// SPDX-License-Identifier: MIT OR GPL-2.0
/*
 * Empty module named "nvidia". NVML and libcuda look for /sys/module/nvidia
 * (initstate, version) before they talk to the driver; with nvidia_rs in place
 * of the original that directory is missing. This module provides it and
 * nothing else: no device, no hardware access.
 */
#include <linux/module.h>

static int __init nvidia_placeholder_init(void) { return 0; }
static void __exit nvidia_placeholder_exit(void) { }
module_init(nvidia_placeholder_init);
module_exit(nvidia_placeholder_exit);
MODULE_LICENSE("Dual MIT/GPL");
MODULE_DESCRIPTION("placeholder for the original driver's module name while nvidia_rs is loaded");
MODULE_VERSION(NVIDIA_PLACEHOLDER_VERSION);
