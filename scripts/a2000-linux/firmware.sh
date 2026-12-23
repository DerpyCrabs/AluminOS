#!/usr/bin/env bash
# Use exactly the signed GA10x inputs of the AluminOS physical target.
# No firmware or driver installation on the host.
set -euo pipefail
if (( $# > 1 )); then echo "usage: $0 [directory]" >&2; exit 2; fi
cd "${1:-$(dirname "$0")/../../target/nvidia/firmware/615.78.08}"
sha256sum --check --strict <<'SHA256'
ad36e2044f76df6d0715031acb665c20cfcc70b0611748e41391b733a0d1db50  booter_load-615.78.08.bin
8f68eb5bc034009f5b874aa0aa5da81ecc1fdad8e892c16afd862d78cf34fdc2  booter_unload-615.78.08.bin
82428f532240727e95bb3083fbaaba9b2cc7b937314323f2d546ce7245f27fad  bootloader-615.78.08.bin
a20100cafd5a85e22b3e13188339730c6ced94bd5f654984dd2ed274ed58d584  gsp-615.78.08.bin
c692fb14ad4f499c6aee1b9e144e6905148c420e6225b17cb2937366c1e507ad  LICENSE
eed53d76248582d71c629e8b6230aee48ce673c91d782301c94e98ac6a6db7aa  ucodes-615.78.08.bin
SHA256
