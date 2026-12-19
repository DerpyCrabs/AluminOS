//! Host-only integration of production architectural predicates and boot contracts.
extern crate alloc;
#[cfg(test)]
#[path = "../../../arch/aarch64/paging.rs"]
pub mod arm_paging;
#[cfg(test)]
#[path = "../../../arch/x86_64/paging.rs"]
pub mod x86_paging;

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
pub mod boot_memory;
#[cfg(test)]
#[path = "../../../kernel/src/boot_store.rs"]
mod boot_store;
#[cfg(test)]
#[path = "../../../tests/heap/tests.rs"]
mod heap_tests;
#[cfg(test)]
#[path = "../../../kernel/src/memory_probe.rs"]
pub mod memory_probe;
#[cfg(test)]
#[path = "../../../kernel/src/probe_store.rs"]
mod probe_store;
#[cfg(test)]
mod probe_store_tests;
#[cfg(test)]
mod display_tests;
#[cfg(test)]
pub mod frame_owner_tests;
#[cfg(test)]
mod mapping_tests;
#[cfg(test)]
#[path = "../../../arch/x86_64/host_tests.rs"]
mod x86;

#[cfg(test)]
mod interrupt_tests;

#[cfg(test)]
pub mod irq_boot_tests;

#[cfg(test)]
#[path = "../../../arch/aarch64/interrupt_host.rs"]
mod arm_interrupt_tests;
#[cfg(test)]
#[path = "../../../arch/x86_64/interrupt_host.rs"]
pub mod x86_interrupt_tests;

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
pub mod context_tests;

#[cfg(test)]
#[path = "../../../kernel/src/pci_device.rs"]
pub mod pci_device;
pub mod derpl_bridge {
    pub mod input_router {
        include!(concat!(env!("OUT_DIR"), "/router.rs"));
    }
    include!(concat!(env!("OUT_DIR"), "/pci_bus_bridge.rs"));
    include!(concat!(env!("OUT_DIR"), "/boot_tables_bridge.rs"));
    include!(concat!(env!("OUT_DIR"), "/kernel_heap_bridge.rs"));
    include!(concat!(env!("OUT_DIR"), "/audio_mixer_bridge.rs"));
    include!(concat!(env!("OUT_DIR"), "/intel_dp_aux_bridge.rs"));
    include!(concat!(env!("OUT_DIR"), "/intel_display_ctrl_bridge.rs"));
    include!(concat!(env!("OUT_DIR"), "/intel_gpu_exec_bridge.rs"));
    include!(concat!(env!("OUT_DIR"), "/nvidia_gpu_ctrl_bridge.rs"));
}
#[cfg(test)]
mod input_handoff_tests;

#[cfg(test)]
#[path = "../../../arch/x86_64/entropy.rs"]
pub mod entropy;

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
#[path = "../../../kernel/src/browser_diagnostics.rs"]
mod browser_diagnostics;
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
#[cfg(test)]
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
#[path="../../../kernel/src/nvidia/nvidia_gpu_va.rs"]
mod nvidia_gpu_va;
#[cfg(test)]
mod nvidia_gpu_vram_tests;
#[cfg(test)]
mod gpu_output_poll_tests;
#[cfg(test)]
mod gpu_presentations_tests;

#[cfg(test)]
mod smp_runtime {
    pub fn ready_mask() -> u64 { 0b101 }

    #[test]
    fn audio_worker_uses_online_secondary_cpu() {
        assert_eq!(super::audio_session::worker_home(), Some(2));
    }
}

#[cfg(test)]
#[path = "../../../kernel/src/audio_session.rs"]
mod audio_session;

#[cfg(test)]
#[path="../../../kernel/src/service_publication.rs"]
mod service_publication;


#[cfg(test)]
#[path = "../../../kernel/src/shutdown_chord.rs"]
mod shutdown_chord;

#[cfg(test)]
#[path = "../../../kernel/src/boot_journal.rs"]
mod boot_journal;

#[cfg(test)]
#[path = "../../../kernel/src/vtd.rs"]
mod vtd;

#[cfg(test)]
#[path = "../../../board/qemu-q35/dma.rs"]
mod q35_dma;

#[cfg(test)]
#[path = "../../../kernel/src/acpi_host.rs"]
pub mod acpi_host;

#[cfg(test)]
#[path = "../../../kernel/src/nvidia/nvidia_gpu_vm.rs"]
mod nvidia_gpu_vm;

#[cfg(test)]
#[path = "../../../kernel/src/intel/intel_guc_firmware.rs"]
mod intel_guc_firmware;

#[cfg(test)]
#[path = "../../../kernel/src/intel/intel_guc_upload.rs"]
mod intel_guc_upload;

#[cfg(test)]
#[path = "../../../kernel/src/pci_guest.rs"]
pub mod pci_guest;

#[cfg(test)]
#[path = "../../../kernel/src/dma.rs"]
pub mod dma;
