// SPDX-License-Identifier: MIT
//! Executed in the native guest, using the same layout and copy entry points as NVK.
use crate::{copy, extent::{Extent4D, Offset4D}, format::Format,
    image::{Image, ImageDim, ImageInitInfo, IMAGE_USAGE_LINEAR_BIT, IMAGE_USAGE_UNCOMPRESSED_BIT},
    modifiers::DRM_FORMAT_MOD_INVALID};
use core::mem::MaybeUninit;

pub fn run() {
    let mut dev = nil_rs_bindings::nv_device_info::default();
    dev.cls_eng3d = 0xc797;
    let format = Format::try_from(nil_rs_bindings::PIPE_FORMAT_R8G8B8A8_UNORM).unwrap();
    let mut info = ImageInitInfo {
        dim: ImageDim::_2D, format,
        extent_px: Extent4D::new(1919, 1079, 1, 1),
        levels: 1, samples: 1, usage: IMAGE_USAGE_LINEAR_BIT,
        modifier: DRM_FORMAT_MOD_INVALID, explicit_row_stride_B: 0, max_alignment_B: 0,
    };
    let mut output = MaybeUninit::uninit();
    assert!(Image::nil_image_init(&dev, output.as_mut_ptr(), &info));
    let linear = unsafe { output.assume_init_read() };
    assert_eq!(linear.levels[0].row_stride_B, 7680);
    assert_eq!(linear.size_B, 7680 * 1079);
    assert_eq!(linear.pte_kind, 0);

    // A rejected request must leave caller storage untouched, and a subsequent
    // valid request must still work after the native unwind boundary.
    let mut unchanged = linear.clone();
    info.levels = 2; // Linear mipmapped images are unsupported.
    assert!(!Image::nil_image_init(&dev, &mut unchanged, &info));
    assert_eq!(unchanged, linear);
    info.levels = 1;
    assert!(Image::nil_image_init(&dev, &mut unchanged, &info));
    assert_eq!(unchanged, linear);

    info.usage = IMAGE_USAGE_UNCOMPRESSED_BIT;
    info.levels = 5;
    info.extent_px.array_len = 3;
    assert!(Image::nil_image_init(&dev, output.as_mut_ptr(), &info));
    let tiled = unsafe { output.assume_init_read() };
    assert!(tiled.pte_kind != 0);
    assert!(tiled.align_B.is_power_of_two());
    assert_eq!(tiled.size_B, tiled.array_stride_B * 3);
    for level in 0..4 {
        let start = tiled.levels[level].offset_B;
        let size = tiled.nil_image_level_layer_size_B(level as u32);
        assert!(start + size <= tiled.levels[level + 1].offset_B);
    }
    assert!(tiled.levels[4].offset_B + tiled.nil_image_level_layer_size_B(4)
        <= tiled.array_stride_B);

    // Odd dimensions cross GOB boundaries and exercise partial edge copies.
    info.levels = 1;
    info.extent_px = Extent4D::new(67, 19, 1, 1);
    assert!(Image::nil_image_init(&dev, output.as_mut_ptr(), &info));
    let image = unsafe { output.assume_init_read() };
    let bytes = 67 * 4 * 19;
    let src: alloc::vec::Vec<u8> = (0..bytes).map(|i| ((i * 37 + i / 19) & 255) as u8).collect();
    let mut dst = alloc::vec![0xa5; bytes + 128];
    let mut storage = alloc::vec![0xa5; image.size_B as usize + 128];
    let extent = Extent4D::new(67 * 4, 19, 1, 1);
    let offset = Offset4D::new(0, 0, 0, 0);
    unsafe {
        copy::nil_copy_linear_to_tiled(storage.as_mut_ptr().add(64).cast(), extent,
            src.as_ptr().cast(), 67 * 4, bytes, offset, extent, &image.levels[0].tiling);
        copy::nil_copy_tiled_to_linear(dst.as_mut_ptr().add(64).cast(), 67 * 4, bytes,
            storage.as_ptr().add(64).cast(), extent, offset, extent, &image.levels[0].tiling);
    }
    assert_eq!(&dst[64..64 + bytes], src.as_slice());
    for buffer in [&dst, &storage] {
        assert!(buffer[..64].iter().all(|&b| b == 0xa5));
        assert!(buffer[buffer.len() - 64..].iter().all(|&b| b == 0xa5));
    }
}
