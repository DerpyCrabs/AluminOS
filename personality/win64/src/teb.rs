pub const TEB_HOME_CPU_OFFSET: u64 = 0x1880;

#[repr(C, align(4096))]
#[derive(Debug, Clone)]
pub struct Teb {
    pub exception_list: u64,
    pub stack_base: u64,
    pub stack_limit: u64,
    pub sub_system_tib: u64,
    pub fiber_data: u64,
    pub arbitrary_user_pointer: u64,
    pub self_ptr: u64,
    _reserved_38: [u8; 8],
    pub client_id_process: u64,
    pub client_id_thread: u64,
    _reserved_50: [u8; 8],
    pub tls_pointer: u64,
    pub peb: u64,
    pub last_error: u32,
    _reserved_6c: [u8; 5140],
    pub tls_slots: [u64; 64],
    _reserved_1680: [u8; 512],
    pub home_cpu: u32,
}
const _: () = {
    assert!(core::mem::offset_of!(Teb, exception_list) == 0);
    assert!(core::mem::offset_of!(Teb, stack_base) == 8);
    assert!(core::mem::offset_of!(Teb, stack_limit) == 16);
    assert!(core::mem::offset_of!(Teb, sub_system_tib) == 24);
    assert!(core::mem::offset_of!(Teb, fiber_data) == 32);
    assert!(core::mem::offset_of!(Teb, arbitrary_user_pointer) == 40);
    assert!(core::mem::offset_of!(Teb, self_ptr) == 48);
    assert!(core::mem::offset_of!(Teb, client_id_process) == 64);
    assert!(core::mem::offset_of!(Teb, client_id_thread) == 72);
    assert!(core::mem::offset_of!(Teb, tls_pointer) == 88);
    assert!(core::mem::offset_of!(Teb, peb) == 96);
    assert!(core::mem::offset_of!(Teb, last_error) == 104);
    assert!(core::mem::offset_of!(Teb, tls_slots) == 5248);
    assert!(core::mem::offset_of!(Teb, home_cpu) == TEB_HOME_CPU_OFFSET as usize);
};
impl Teb {
    pub fn init(
        self_va: u64,
        peb_va: u64,
        stack_base: u64,
        stack_limit: u64,
        pid: u64,
        tid: u64,
    ) -> Self {
        Self {
            exception_list: u64::MAX,
            stack_base: stack_base,
            stack_limit: stack_limit,
            sub_system_tib: 0,
            fiber_data: 0,
            arbitrary_user_pointer: 0,
            self_ptr: self_va,
            _reserved_38: [0; 8],
            client_id_process: pid,
            client_id_thread: tid,
            _reserved_50: [0; 8],
            tls_pointer: 0,
            peb: peb_va,
            last_error: 0,
            _reserved_6c: [0; 5140],
            tls_slots: [0; 64],
            _reserved_1680: [0; 512],
            home_cpu: u32::MAX,
        }
    }
}
#[repr(C, align(4096))]
#[derive(Debug, Clone)]
pub struct Peb {
    _reserved_0: [u8; 2],
    pub being_debugged: u8,
    _reserved_3: [u8; 13],
    pub image_base_address: u64,
    pub ldr: u64,
    pub process_parameters: u64,
    _reserved_28: [u8; 8],
    pub process_heap: u64,
    _reserved_38: [u8; 128],
    pub number_of_processors: u32,
    _reserved_bc: [u8; 92],
    pub os_major_version: u32,
    pub os_minor_version: u32,
    pub os_build_number: u16,
    _reserved_122: [u8; 2],
    pub os_platform_id: u32,
    _reserved_128: [u8; 0x400 - 0x128],
    pub process_params_storage: [u8; 0x400],
}
const _: () = {
    assert!(core::mem::offset_of!(Peb, being_debugged) == 2);
    assert!(core::mem::offset_of!(Peb, image_base_address) == 16);
    assert!(core::mem::offset_of!(Peb, ldr) == 24);
    assert!(core::mem::offset_of!(Peb, process_parameters) == 32);
    assert!(core::mem::offset_of!(Peb, process_heap) == 48);
    assert!(core::mem::offset_of!(Peb, number_of_processors) == 184);
    assert!(core::mem::offset_of!(Peb, os_major_version) == 280);
    assert!(core::mem::offset_of!(Peb, os_minor_version) == 284);
    assert!(core::mem::offset_of!(Peb, os_build_number) == 288);
    assert!(core::mem::offset_of!(Peb, os_platform_id) == 292);
    assert!(core::mem::offset_of!(Peb, process_params_storage) == 0x400);
    assert!(core::mem::size_of::<Peb>() == 4096);
};
impl Peb {
    pub fn init(image_base: u64, num_cpus: u32) -> Self {
        let mut params = [0u8; 0x400];
        params[0..4].copy_from_slice(&0x400u32.to_le_bytes()); // MaximumLength
        params[4..8].copy_from_slice(&0x400u32.to_le_bytes()); // Length
        params[8..12].copy_from_slice(&1u32.to_le_bytes()); // Flags: RTL_USER_PROC_PARAMS_NORMALIZED
        params[0x20..0x28].copy_from_slice(&0x1000u64.to_le_bytes()); // StandardInput
        params[0x28..0x30].copy_from_slice(&0x1001u64.to_le_bytes()); // StandardOutput
        params[0x30..0x38].copy_from_slice(&0x1002u64.to_le_bytes()); // StandardError
        Self {
            _reserved_0: [0; 2],
            being_debugged: 0,
            _reserved_3: [0; 13],
            image_base_address: image_base,
            ldr: 0,
            process_parameters: 0,
            _reserved_28: [0; 8],
            process_heap: 0,
            _reserved_38: [0; 128],
            number_of_processors: num_cpus,
            _reserved_bc: [0; 92],
            os_major_version: 10,
            os_minor_version: 0,
            os_build_number: 19045,
            _reserved_122: [0; 2],
            os_platform_id: 2,
            _reserved_128: [0; 0x400 - 0x128],
            process_params_storage: params,
        }
    }
}
#[repr(C)]
#[derive(Debug, Clone)]
pub struct PebLdrData {
    pub length: u32,
    pub initialized: u8,
    _reserved_5: [u8; 3],
    pub ss_handle: u64,
    pub in_load_order_module_list: [u64; 2],
    pub in_memory_order_module_list: [u64; 2],
    pub in_initialization_order_module_list: [u64; 2],
}
const _: () = {
    assert!(core::mem::offset_of!(PebLdrData, length) == 0);
    assert!(core::mem::offset_of!(PebLdrData, initialized) == 4);
    assert!(core::mem::offset_of!(PebLdrData, ss_handle) == 8);
    assert!(core::mem::offset_of!(PebLdrData, in_load_order_module_list) == 16);
    assert!(core::mem::offset_of!(PebLdrData, in_memory_order_module_list) == 32);
    assert!(core::mem::offset_of!(PebLdrData, in_initialization_order_module_list) == 48);
};
#[repr(C)]
#[derive(Debug, Clone)]
pub struct RtlUserProcessParameters {
    pub maximum_length: u32,
    pub length: u32,
    pub flags: u32,
    pub debug_flags: u32,
    pub console_handle: u64,
    _reserved_18: [u8; 8],
    pub standard_input: u64,
    pub standard_output: u64,
    pub standard_error: u64,
    _reserved_38: [u8; 40],
    pub image_path_name: [u64; 2],
    pub command_line: [u64; 2],
    pub environment: u64,
}
const _: () = {
    assert!(core::mem::offset_of!(RtlUserProcessParameters, maximum_length) == 0);
    assert!(core::mem::offset_of!(RtlUserProcessParameters, length) == 4);
    assert!(core::mem::offset_of!(RtlUserProcessParameters, flags) == 8);
    assert!(core::mem::offset_of!(RtlUserProcessParameters, debug_flags) == 12);
    assert!(core::mem::offset_of!(RtlUserProcessParameters, console_handle) == 16);
    assert!(core::mem::offset_of!(RtlUserProcessParameters, standard_input) == 32);
    assert!(core::mem::offset_of!(RtlUserProcessParameters, standard_output) == 40);
    assert!(core::mem::offset_of!(RtlUserProcessParameters, standard_error) == 48);
    assert!(core::mem::offset_of!(RtlUserProcessParameters, image_path_name) == 96);
    assert!(core::mem::offset_of!(RtlUserProcessParameters, command_line) == 112);
    assert!(core::mem::offset_of!(RtlUserProcessParameters, environment) == 128);
};
