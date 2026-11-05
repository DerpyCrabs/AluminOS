"""Prepare upstream MIT NVK Video and push encoding for the native Rust ABI."""
import re

from generated import generate_files, write_changed
from target_bindings import binding_c_args


def adapt_video(text):
    if 'SPDX-License-Identifier: MIT' not in text:
        raise ValueError('expected MIT NVK Rust source')
    text = re.sub(r'\bstd::(ptr|mem|ffi|ops|slice)\b', r'core::\1', text)
    if 'std::' in text:
        raise ValueError('unhandled NVK Rust runtime dependency')
    lines = text.splitlines(keepends=True)
    index = max((i + 1 for i, line in enumerate(lines) if line.startswith(('//!', '#!['))), default=0)
    lines.insert(index, '#[allow(unused_imports)] use alloc::{boxed::Box, vec::Vec};\n')
    return ''.join(lines)


def adapt_h264(text):
    # A valid all-intra SPS may have no reference frames. The firmware error
    # index then stays at zero rather than dividing by an empty reference ring.
    old = 'self.frame_num % u32::from(sps.max_num_ref_frames)'
    if text.count(old) != 1:
        raise ValueError('pinned NVK H264 reference-index expression changed')
    return text.replace(old, 'self.frame_num.checked_rem(u32::from(sps.max_num_ref_frames)).unwrap_or(0)')


def prepare_sources(work):
    source = work / 'target-source/src/nouveau'
    for upstream, destination in [(source / 'vulkan/rust', work / 'target-nvk-rust'),
                                   (source / 'headers/nv_push_rs', work / 'target-nv-push')]:
        destination.mkdir(exist_ok=True)
        for path in upstream.rglob('*.rs'):
            relative = path.relative_to(upstream)
            output = destination / relative
            output.parent.mkdir(parents=True, exist_ok=True)
            text = adapt_video(path.read_text())
            if relative.as_posix() == "video/decode/h264.rs":
                text = adapt_h264(text)
            if relative.as_posix() == 'lib.rs':
                text = '#![no_std]\n#[macro_use] extern crate alloc;\n' + text
            write_changed(output, text.encode())


def generate_header(work):
    upstream = work / 'target-source/src/nouveau/vulkan/rust'
    output = work / 'target-nvk/nvk_rust.h'
    generate_files([str(work / 'target-host-tools/bin/cbindgen'), '-q', '--config',
                    str(upstream / 'cbindgen.toml'), '--lang', 'c', '--output', str(output),
                    '--', str(upstream / 'lib.rs')], [output])


def generate_bindings(work, entry, command, includes, env):
    source = work / 'target-source'
    out = work / 'target-nvk-bindings'
    out.mkdir(exist_ok=True)
    wrapper = out / 'nvk_inline_wrappers.c'
    bindings = out / 'lib.rs'
    # Use the adapted NVK declarations, including the native instance layout.
    header = out / 'bindings.h'
    raw = (source / 'src/nouveau/vulkan/rust/bindings.h').read_text()
    raw = raw.replace('"nouveau/vulkan/', '"')
    write_changed(header, raw.encode())
    args = binding_c_args(command)
    command = [str(work / 'target-host-tools/bin/bindgen'), str(header),
               '--output', str(bindings), '--use-core', '--wrap-unsafe-ops',
               '--no-prepend-enum-name', '--with-derive-default',
               '--allowlist-type', 'Std.*|vk_video.*|.*nv.*|Vk.*|vk.*',
               '--allowlist-function', '.*vk_find.*|.*vk_video.*|nvk.*',
               '--allowlist-function', 'vk_buffer_address', '--allowlist-var', '.*SUBC.*',
               '--experimental', '--wrap-static-fns', '--wrap-static-fns-path', str(wrapper),
               '--rust-target', 'nightly', '--rust-edition', '2021',
               '--', *args, *['-I' + str(p) for p in includes]]
    generate_files(command, [bindings, wrapper], cwd=entry['directory'],
                   env=dict(env, LIBCLANG_PATH='/usr/lib/llvm-18/lib'))
    prepare_sources(work)
    return wrapper
