//! Host-only integration of production architectural predicates and boot contracts.
extern crate alloc;
#[cfg(test)]
mod intel_guc_tests;
#[cfg(test)]
mod intel_display_tests;
#[cfg(test)]
#[path = "../../../kernel/src/ext4_read_contract.rs"]
mod ext4_read_contract;
#[cfg(test)]
#[path = "../../../arch/aarch64/host_tests.rs"]
mod arm;
#[cfg(test)]
#[path = "../../../kernel/src/boot_memory.rs"]
mod boot_memory;
#[cfg(test)]
#[path = "../../../kernel/src/boot_store.rs"]
mod boot_store;
#[cfg(test)]
#[path = "../../../tests/heap/tests.rs"]
mod heap_tests;
#[cfg(test)]
#[path = "../../../kernel/src/memory_probe.rs"]
mod memory_probe;
#[cfg(test)]
#[path = "../../../kernel/src/probe_store.rs"]
mod probe_store;
#[cfg(test)]
mod probe_store_tests;
#[cfg(test)]
mod display_tests;
#[cfg(test)]
mod frame_owner_tests;
#[cfg(test)]
mod mapping_tests;
#[cfg(test)]
#[path = "../../../arch/x86_64/host_tests.rs"]
mod x86;

#[cfg(test)]
mod interrupt_tests;

#[cfg(test)]
mod irq_boot_tests;

#[cfg(test)]
#[path = "../../../arch/aarch64/interrupt_host.rs"]
mod arm_interrupt_tests;
#[cfg(test)]
#[path = "../../../arch/x86_64/interrupt_host.rs"]
mod x86_interrupt_tests;

#[cfg(test)]
mod runtime_tests;
#[cfg(test)]
mod acpi_resources_tests;
#[cfg(test)]
mod acpi_host_tests;

#[cfg(test)]
mod pci_guest_tests;

#[cfg(test)]
mod pci_device_tests;

#[cfg(test)]
mod dma_owner_tests;

#[cfg(test)]
mod context_tests;

#[cfg(test)]
#[path = "../../../kernel/src/pci_device.rs"]
mod pci_device;
#[cfg(test)]
mod input_handoff_tests;

#[cfg(test)]
#[path = "../../../arch/x86_64/entropy.rs"]
mod entropy;

#[cfg(test)]
mod arm_static_blocks_tests;

#[cfg(test)]
mod x86_static_blocks_tests;

// The shared BootStore fixture uses ARM's actual numeric journal policy. The
// x86 descriptor/transition predicates remain separately exercised above.
#[cfg(test)]
use arm as arch;

#[cfg(test)]
mod irq_tokens_tests;

#[cfg(test)]
mod nvidia_probe_tests;

#[cfg(test)]
#[path="../../../kernel/src/shared_mappings.rs"]
mod shared_mappings;

#[cfg(test)]
mod block_fault_tests;

#[cfg(test)]
#[path = "../../../kernel/src/ux_trace.rs"]
mod ux_trace;
#[cfg(test)]
#[path = "../../../kernel/src/frame_signals.rs"]
mod frame_signals;

#[cfg(test)]
mod nvidia_falcon_tests;

#[cfg(test)]
mod nvidia_firmware_tests;

#[cfg(test)]
mod nvidia_vbios_tests;

#[cfg(test)]
mod nvidia_fwsec_tests;

#[cfg(test)]
mod nvidia_gsp_tests;
#[cfg(test)]
mod nvidia_gpu_vm_tests;
mod nvidia_bar1_tests;
#[cfg(test)]
mod nvidia_gpu_va_tests;
#[cfg(test)]
mod nvidia_gpu_bindings_tests;
#[cfg(test)]
mod nvidia_ce_tests;
#[cfg(test)]
mod nvidia_gr_tests;
#[cfg(test)]
mod nvidia_video_tests;
#[cfg(test)]
mod nvidia_display_tests;

#[cfg(test)]
mod nvidia_compute_image_tests;

#[cfg(test)]
#[path="../../../kernel/src/nvidia_gpu_va.rs"]
mod nvidia_gpu_va;
#[cfg(test)]
mod nvidia_gpu_vram_tests;
#[cfg(test)]
mod gpu_output_poll_tests;
#[cfg(test)]
mod gpu_presentations_tests;

#[cfg(test)]
#[path = "../../../kernel/src/audio_session.rs"]
mod audio_session;

#[cfg(test)]
#[path="../../../kernel/src/service_publication.rs"]
mod service_publication;

#[cfg(test)]
mod board {pub const CXX_LARGE_BOOT_ARENA:bool=false;}

#[cfg(test)]
#[path = "../../../kernel/src/shutdown_chord.rs"]
mod shutdown_chord;

#[cfg(test)]
#[path = "../../../kernel/src/boot_journal.rs"]
mod boot_journal;

#[cfg(test)]
#[path = "../../../kernel/src/vtd.rs"]
mod vtd;
