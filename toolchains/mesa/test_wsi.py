#!/usr/bin/env python3
"""Runner-only native WSI surface lifecycle test; no GPU/display acceptance."""
from pathlib import Path
import argparse
import subprocess
import time

def main():
    root = Path(__file__).resolve().parents[2]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--headers', required=True, type=Path)
    args = parser.parse_args()
    output = root/'target/wsi-tests'/str(time.time_ns())
    output.mkdir(parents=True)
    stubs = output/'mesa-runtime'
    (stubs/'c11').mkdir(parents=True)
    (stubs/'util').mkdir()
    (stubs/'util/os_time.h').write_text('#include <stdint.h>\nint64_t os_time_get_nano(void);\nvoid os_time_sleep(int64_t);\n')
    for header in ['vk_alloc.h', 'vk_device.h', 'vk_physical_device.h', 'nvk_device.h', 'nvk_physical_device.h', 'nvk_entrypoints.h', 'vk_instance.h',
                   'vk_queue.h', 'vk_fence.h', 'vk_semaphore.h', 'vk_sync.h', 'c11/threads.h']:
        (stubs/header).write_text('#include "runtime.h"\n')
    window = (root/'toolchains/mesa/anv_native_window_present.c').read_text()
    (stubs/'window-waits.h').write_text(
        window[window.index('struct desktop_chain {'):window.index('/* Native WSI accepts')] +
        window[window.index('static VkResult desktop_wait_fence'):window.index('static VkResult anv_window_allocate')])
    for name, extra in [('native-wsi-test', []), ('native-swapchain-test', ['nvk_native_swapchain.c']),
                        ('native-swapchain-dispatch-test', ['nvk_native_swapchain.c']), ('native-direct-present-test', []),
                        ('native-window-present-test', [])]:
        flags = ['-ffunction-sections', '-Wl,--gc-sections'] if name == 'native-window-present-test' else []
        subprocess.run(['cc',*flags,'-std=c11','-Wall','-Wextra','-Werror','-g',
                        '-D_POSIX_C_SOURCE=200809L', '-I'+str(args.headers),'-I'+str(root/'toolchains/mesa'),
                        '-I'+str(stubs), '-I'+str(root/'toolchains/mesa/fixtures/wsi-dispatch'),
                        str(root/'toolchains/mesa/nvk_native_wsi.c'),
                        *[str(root/'toolchains/mesa'/p) for p in extra],
                        str(root/'toolchains/mesa/fixtures'/(name+'.c')),
                        '-o',str(output/name)],check=True)
        subprocess.run([str(output/name)],check=True,timeout=5)


if __name__ == "__main__":
    main()
