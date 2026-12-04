// SPDX-License-Identifier: MIT OR GPL-2.0
/*
 * Empty module named "nvidia_uvm", the companion of the "nvidia" placeholder:
 * tools that check for the original's UVM module find /sys/module/nvidia_uvm.
 * The UVM device itself is served by nvidia_rs.
 */
#include <linux/module.h>

static int __init nvidia_uvm_placeholder_init(void) { return 0; }
static void __exit nvidia_uvm_placeholder_exit(void) { }
module_init(nvidia_uvm_placeholder_init);
module_exit(nvidia_uvm_placeholder_exit);
MODULE_LICENSE("Dual MIT/GPL");
MODULE_DESCRIPTION("placeholder for the original driver's UVM module name while nvidia_rs is loaded");
MODULE_VERSION(NVIDIA_PLACEHOLDER_VERSION);
