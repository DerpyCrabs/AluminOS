use aluminos_win64::{
    abi::{Win32Api, is_vulkan_dll},
    vulkan::*,
    window::*,
};

#[test]
fn classes_handles_and_lifecycle() {
    let mut m = WindowManager::new();
    let atom = m.register_class("Main", 12, 8, 3);
    assert_ne!(atom, 0);
    assert_eq!(m.register_class("MAIN", 1, 2, 0), 0);
    assert_eq!(m.class_by_name("main").unwrap().instance, 8);
    assert_eq!(m.class_by_atom(atom).unwrap().style, 3);
    assert!(m.create_window(0u16, "", 0, 0, 1, 1, 0, 0, 22).is_none());
    let a = m
        .create_window(atom, "First", -1, 2, 100, 200, 0x10000000, 0, 22)
        .unwrap();
    let b = m
        .create_window("main", "Second", 0, 0, 1, 2, 0, 0, 23)
        .unwrap();
    assert_eq!((a, b), (0x10000, 0x10010));
    assert!(m.get(a).unwrap().visible);
    assert_eq!(m.get(a).unwrap().wnd_proc, 12);
    m.get_mut(b).unwrap().user_data = 42;
    assert_eq!(m.get(b).unwrap().user_data, 42);
    assert_eq!(m.hwnd_for_native(22), Some(a));
    assert_eq!(m.native_id(b), Some(23));
    m.focus_hwnd = a;
    m.foreground_hwnd = b;
    assert_eq!(m.destroy_window(a), Some(22));
    assert_eq!((m.focus_hwnd, m.foreground_hwnd), (0, b));
    assert_eq!(m.hwnd_for_native(22), None);
    assert_eq!(m.destroy_window(a), None);
}

#[test]
fn filtered_queue_retains_order_and_quit() {
    let mut m = WindowManager::new();
    let first = WinMsg {
        hwnd: 10,
        message: WM_CLOSE,
        ..Default::default()
    };
    let second = WinMsg {
        hwnd: 20,
        message: WM_KEYUP,
        ..Default::default()
    };
    m.post_message(first);
    m.post_message(second);
    m.post_quit(3);
    assert_eq!(
        m.peek_message(20, WM_KEYDOWN, WM_CHAR, PM_NOREMOVE),
        Some(second)
    );
    assert_eq!(
        m.peek_message(20, WM_KEYDOWN, WM_CHAR, PM_REMOVE),
        Some(second)
    );
    assert_eq!(
        m.peek_message(20, WM_KEYDOWN, WM_CHAR, PM_REMOVE)
            .map(|v| (v.message, v.wparam)),
        Some((WM_QUIT, 3))
    );
    assert_eq!(m.peek_message(0, 0, 0, PM_REMOVE), Some(first));
    assert_eq!(m.peek_message(0, 0, 0, PM_REMOVE), None);
}

#[test]
fn input_accumulates_and_drains() {
    let mut m = WindowManager::new();
    m.set_key(255, true);
    assert!(m.is_key_down(255));
    assert!(!m.is_key_down(0));
    m.set_key(255, false);
    assert!(!m.is_key_down(255));
    m.push_raw_mouse_delta(-3, 4);
    m.push_raw_mouse_delta(1, -8);
    assert_eq!(m.take_raw_mouse_delta(), (-2, -4));
    assert_eq!(m.take_raw_mouse_delta(), (0, 0));
}

#[test]
fn extension_translation_and_layout() {
    assert_eq!(
        rewrite_instance_extensions(&[
            VK_KHR_WIN32_SURFACE_NAME,
            "other",
            VK_KHR_WIN32_SURFACE_NAME
        ]),
        ["other", VK_KHR_SURFACE_NAME]
    );
    assert_eq!(
        rewrite_instance_extensions(&[VK_KHR_SURFACE_NAME, VK_KHR_WIN32_SURFACE_NAME, "other"]),
        [VK_KHR_SURFACE_NAME, "other"]
    );
    assert_eq!(rewrite_instance_extensions(&["other"]), ["other"]);
    let p = make_extension_properties("abc", 7);
    assert_eq!(core::mem::size_of_val(&p), 260);
    assert_eq!(
        core::mem::offset_of!(VkExtensionProperties, spec_version),
        256
    );
    assert_eq!(&p.extension_name[..4], b"abc\0");
    assert_eq!(p.spec_version, 7);
    assert_eq!(
        make_extension_properties(&"A".repeat(300), 1).extension_name[255],
        0
    );
    assert_eq!(core::mem::size_of::<VkWin32SurfaceCreateInfoKHR>(), 40);
    assert_eq!(core::mem::offset_of!(VkWin32SurfaceCreateInfoKHR, hwnd), 32);
}

#[test]
fn procedures_and_dll_names() {
    use Win32Api::*;
    for (dll, name, api) in [
        (
            "USER32.DLL",
            "RegisterRawInputDevices",
            RegisterRawInputDevices,
        ),
        ("Gdi32.dll", "GetDeviceCaps", GetDeviceCaps),
        ("winmm.dll", "timeGetTime", TimeGetTime),
        ("advapi32.dll", "RegQueryValueExW", RegQueryValueExW),
        (
            "VULKAN-1.DLL",
            "vkCreateWin32SurfaceKHR",
            VkCreateWin32SurfaceKHR,
        ),
        ("kernel32.dll", "HeapDestroy", HeapDestroy),
    ] {
        assert_eq!(Win32Api::lookup(dll, name), Some(api));
        assert_eq!(Win32Api::lookup("unknown.dll", name), None);
    }
    assert!(is_vulkan_dll("Vulkan-1.DLL"));
    assert!(!is_vulkan_dll("vulkan.dll"));
    assert_eq!(Win32Api::lookup("kernel32.dll", "GetDeviceCaps"), None);
    assert_eq!(
        classify_vulkan_proc("vkCmdSetBlendConstants"),
        Some(VulkanSpecial::CmdSetBlendConstants)
    );
    assert_eq!(
        classify_vulkan_proc("vkCmdSetExtraPrimitiveOverestimationSizeEXT"),
        Some(VulkanSpecial::CmdSetExtraPrimitiveOverestimationSizeExt)
    );
    assert_eq!(
        classify_vulkan_proc("vkSetDeviceMemoryPriorityEXT"),
        Some(VulkanSpecial::SetDeviceMemoryPriorityExt)
    );
    assert_eq!(
        classify_vulkan_proc("vkGetPhysicalDeviceWin32PresentationSupportKHR"),
        Some(VulkanSpecial::GetPhysicalDeviceWin32PresentationSupportKhr)
    );
    assert_eq!(classify_vulkan_proc("vkCreateDevice"), Some(VulkanSpecial::CreateDevice));
    assert_eq!(classify_vulkan_proc("vkDestroyDevice"), Some(VulkanSpecial::DestroyDevice));
    assert_eq!(classify_vulkan_proc("vkQueueSubmit"), None);

    // Regression: commands with >5 integer/pointer arguments must never be
    // truncated (vkCmdBindVertexBuffers2EXT takes 7 args including stack pStrides).
    use aluminos_win64::vulkan::vulkan_int_arity;
    assert_eq!(vulkan_int_arity("vkCmdBindVertexBuffers2"), 7);
    assert_eq!(vulkan_int_arity("vkCmdBindVertexBuffers2EXT"), 7);
    assert_eq!(vulkan_int_arity("vkCmdPushDescriptorSet"), 6);
    assert_eq!(vulkan_int_arity("vkCmdPushDescriptorSetKHR"), 6);
    assert_eq!(vulkan_int_arity("vkGetPhysicalDeviceSparseImageFormatProperties"), 8);
    assert_eq!(vulkan_int_arity("vkCmdBuildAccelerationStructureNV"), 9);
    assert_eq!(vulkan_int_arity("vkCmdPipelineBarrier"), 10);
    assert_eq!(vulkan_int_arity("vkCmdWaitEvents"), 11);
    assert_eq!(vulkan_int_arity("vkCmdTraceRaysNV"), 12);
    assert_eq!(vulkan_int_arity("vkCmdSomeUnknownExtension"), 8);
}

#[test]
fn display_mode_enumeration_includes_native_720p_and_active_override() {
    use aluminos_win64::window::display_mode_for_index;

    let native = (2880, 1920);
    let active = (1280, 720);
    assert_eq!(display_mode_for_index(native, active, u32::MAX), Some((1280, 720)));
    assert_eq!(display_mode_for_index(native, active, u32::MAX - 1), Some((2880, 1920)));
    assert_eq!(display_mode_for_index(native, active, 0), Some((2880, 1920)));

    let mut modes = Vec::new();
    for i in 0..32 {
        match display_mode_for_index(native, active, i) {
            Some(m) => modes.push(m),
            None => break,
        }
    }
    assert!(modes.contains(&(2880, 1920)));
    assert!(modes.contains(&(1920, 1080)));
    assert!(modes.contains(&(1280, 720)));
    assert!(!modes.contains(&(3840, 2160)));
}
