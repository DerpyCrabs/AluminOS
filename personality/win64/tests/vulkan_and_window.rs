use aluminos_win64::{
    abi::{Win32Api, is_vulkan_dll},
    vulkan::*,
    window::*,
};

#[test]
fn classes_handles_and_lifecycle() {
    let mut m = WindowManager::new();
    let atom = m.register_class(1, "Main", 12, 8, 3);
    assert_ne!(atom, 0);
    assert_eq!(m.register_class(1, "MAIN", 1, 2, 0), 0);
    assert_eq!(m.class_by_name(1, "main").unwrap().instance, 8);
    assert_eq!(m.class_by_atom(1, atom).unwrap().style, 3);
    assert!(m.create_window(1, 0u16, "", 0, 0, 1, 1, 0, 0, 22).is_none());
    let a = m
        .create_window(1, atom, "First", -1, 2, 100, 200, 0x10000000, 0, 22)
        .unwrap();
    let b = m
        .create_window(1, "main", "Second", 0, 0, 1, 2, 0, 0, 23)
        .unwrap();
    assert_eq!((a, b), (0x10000, 0x10010));
    assert!(m.get(a).unwrap().visible());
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
    assert_eq!(classify_vulkan_proc("vkQueueSubmit"), Some(VulkanSpecial::QueueSubmit));
    assert_eq!(classify_vulkan_proc("vkQueueSubmit2"), Some(VulkanSpecial::QueueSubmit2));
    assert_eq!(classify_vulkan_proc("vkQueuePresentKHR"), Some(VulkanSpecial::QueuePresentKhr));
    assert_eq!(classify_vulkan_proc("vkQueueWaitIdle"), Some(VulkanSpecial::QueueWaitIdle));
    assert_eq!(classify_vulkan_proc("vkDeviceWaitIdle"), Some(VulkanSpecial::DeviceWaitIdle));
    assert_eq!(classify_vulkan_proc("vkCmdDraw"), None);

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

#[test]
fn hid_scancode_vk_translation_raw_input_and_modifiers() {
    use aluminos_win64::window::{
        RI_MOUSE_LEFT_BUTTON_DOWN, RawInputPacket, WindowManager, hid_scancode_to_win32,
        key_lparam, vk_to_unicode_char,
    };

    // WASD, Space, Enter, Escape, Arrows, Shift/Ctrl/Alt must map to Win32 VK + AT scancodes.
    assert_eq!(hid_scancode_to_win32(26), (b'W', 0x11, false));
    assert_eq!(hid_scancode_to_win32(4), (b'A', 0x1E, false));
    assert_eq!(hid_scancode_to_win32(40), (0x0D, 0x1C, false));
    assert_eq!(hid_scancode_to_win32(41), (0x1B, 0x01, false));
    assert_eq!(hid_scancode_to_win32(44), (0x20, 0x39, false));
    assert_eq!(hid_scancode_to_win32(82), (0x26, 0x48, true)); // Up arrow (extended)
    assert_eq!(hid_scancode_to_win32(225), (0xA0, 0x2A, false)); // VK_LSHIFT

    assert_eq!(vk_to_unicode_char(b'A', false, false), Some(b'a' as u16));
    assert_eq!(vk_to_unicode_char(b'A', true, false), Some(b'A' as u16));
    assert_eq!(vk_to_unicode_char(b'A', true, true), Some(b'a' as u16));
    assert_eq!(vk_to_unicode_char(b'1', true, false), Some(b'!' as u16));
    assert_eq!(vk_to_unicode_char(0x0D, false, false), Some(0x0D));

    let lp_down = key_lparam(0x11, false, true, false);
    assert_eq!(lp_down, 1 | (0x11 << 16));
    let lp_up = key_lparam(0x48, true, false, true);
    assert_eq!(lp_up, 1 | (0x48 << 16) | (1 << 24) | (1 << 30) | (1 << 31));

    let mut wm = WindowManager::new();
    wm.set_key(0xA0, true); // VK_LSHIFT -> mirrors VK_SHIFT
    assert!(wm.is_key_down(0x10));
    wm.set_key(0x01, true); // VK_LBUTTON
    assert_eq!(wm.mouse_wparam_modifiers() & 0x0005, 0x0005); // MK_LBUTTON | MK_SHIFT
    wm.set_key(0x14, true); // CapsLock toggle on
    assert!(wm.is_key_toggled(0x14));

    let h = wm.push_raw_input(RawInputPacket::Mouse {
        dx: -12,
        dy: 34,
        button_flags: RI_MOUSE_LEFT_BUTTON_DOWN,
        button_data: 0,
    });
    let (buf, len) = wm.get_raw_input(h).unwrap().encode(false);
    assert_eq!(len, 48);
    assert_eq!(u32::from_le_bytes(buf[4..8].try_into().unwrap()), 48);
    assert_eq!(i32::from_le_bytes(buf[36..40].try_into().unwrap()), -12);
    assert_eq!(i32::from_le_bytes(buf[40..44].try_into().unwrap()), 34);
    assert_eq!(
        u16::from_le_bytes(buf[28..30].try_into().unwrap()),
        RI_MOUSE_LEFT_BUTTON_DOWN
    );
}
