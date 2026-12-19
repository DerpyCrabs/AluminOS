//! INTEL GPU integration.

pub(crate) mod intel_gpu;
pub(crate) mod intel_gt;
pub(crate) mod intel_gmbus;
pub(crate) mod intel_dp_aux;
pub(crate) mod intel_backlight;
pub(crate) mod intel_display_timing;
pub(crate) mod intel_display_power;
pub(crate) mod intel_dmc;
pub(crate) mod intel_c10_bus;
#[allow(dead_code)]
pub(crate) mod intel_c20;
pub(crate) mod intel_irq;
pub(crate) mod intel_ggtt;
pub(crate) mod intel_memory;
pub(crate) mod intel_application;
pub(crate) mod intel_scene;
pub(crate) mod intel_guc_firmware;
pub(crate) mod intel_guc_boot;
pub(crate) mod intel_guc_mmio;
pub(crate) mod intel_guc_ct_setup;
pub(crate) mod intel_guc_ct;
pub(crate) mod intel_hwconfig;
pub(crate) mod intel_topology;
pub(crate) mod intel_ppgtt;
pub(crate) mod intel_lrc;
pub(crate) mod intel_rcs;
pub(crate) mod intel_guc_transport;
pub(crate) mod intel_guc_upload;
