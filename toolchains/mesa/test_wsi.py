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
    for name, extra in [('native-wsi-test', []), ('native-swapchain-test', ['nvk_native_swapchain.c'])]:
        subprocess.run(['cc','-std=c11','-Wall','-Wextra','-Werror','-g',
                        '-I'+str(args.headers),'-I'+str(root/'toolchains/mesa'),
                        str(root/'toolchains/mesa/nvk_native_wsi.c'),
                        *[str(root/'toolchains/mesa'/p) for p in extra],
                        str(root/'toolchains/mesa/fixtures'/(name+'.c')),
                        '-o',str(output/name)],check=True)
        subprocess.run([str(output/name)],check=True,timeout=5)


if __name__ == "__main__":
    main()
