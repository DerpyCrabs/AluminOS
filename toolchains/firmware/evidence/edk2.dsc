-----BEGIN PGP SIGNED MESSAGE-----
Hash: SHA512

Format: 3.0 (quilt)
Source: edk2
Binary: ovmf, ovmf-ia32, ovmf-legacy, qemu-efi-arm, qemu-efi-aarch64, qemu-efi-riscv64, efi-shell-ia32, efi-shell-x64, efi-shell-arm, efi-shell-aa64, efi-shell-riscv64
Architecture: all
Version: 2024.02-2ubuntu0.10
Maintainer: Ubuntu Developers <ubuntu-devel-discuss@lists.ubuntu.com>
Uploaders: Steve Langasek <vorlon@debian.org>, Serge Hallyn <serge.hallyn@ubuntu.com>, dann frazier <dannf@debian.org>
Homepage: http://www.tianocore.org
Standards-Version: 4.5.0
Vcs-Browser: https://salsa.debian.org/qemu-team/edk2
Vcs-Git: https://salsa.debian.org/qemu-team/edk2.git
Testsuite: autopkgtest
Testsuite-Triggers: dosfstools, grub-efi-amd64-signed, grub-efi-arm64-signed, mtools, openssl, python3-pexpect, python3-virt-firmware, qemu-system-aarch64, qemu-system-arm, qemu-system-misc, qemu-system-x86, qemu-system-x86-64, sbsigntool, shim-signed, xorriso
Build-Depends: bc, debhelper-compat (= 12), dh-exec, dosfstools, dpkg (>= 1.19.3), gcc-aarch64-linux-gnu, gcc-arm-linux-gnueabi, gcc-multilib [i386], gcc-riscv64-linux-gnu, iasl, lsb-release, mtools, nasm, python3, python3-pexpect, qemu-utils, qemu-system-arm (>= 1:2.12+dfsg), qemu-system-x86 (>= 1:2.12+dfsg), uuid-dev, xorriso
Package-List:
 efi-shell-aa64 deb misc optional arch=all
 efi-shell-arm deb misc optional arch=all
 efi-shell-ia32 deb misc optional arch=all
 efi-shell-riscv64 deb misc optional arch=all
 efi-shell-x64 deb misc optional arch=all
 ovmf deb misc optional arch=all
 ovmf-ia32 deb misc optional arch=all
 ovmf-legacy deb misc optional arch=all
 qemu-efi-aarch64 deb misc optional arch=all
 qemu-efi-arm deb misc optional arch=all
 qemu-efi-riscv64 deb misc optional arch=all
Checksums-Sha1:
 79eb3498977a8f22e03958314d0a8687acf0f60f 21761992 edk2_2024.02.orig.tar.xz
 0417ba174c605fbb3989328cd6ef2ea30adbd93a 106544 edk2_2024.02-2ubuntu0.10.debian.tar.xz
Checksums-Sha256:
 3986e42620845cf799ed2cc863fe97603a433e64842e335fe8f4746d9b3b5b21 21761992 edk2_2024.02.orig.tar.xz
 590bbf0244e81e689ce325304c45fe20ac2d5ad9682470e3bc84352e2b1970fd 106544 edk2_2024.02-2ubuntu0.10.debian.tar.xz
Files:
 ad9d5654f65fa6dddf40846d3275ca5b 21761992 edk2_2024.02.orig.tar.xz
 e496f9611b045a934524d49dc29d4f16 106544 edk2_2024.02-2ubuntu0.10.debian.tar.xz
Build-Indep-Architecture: amd64
Original-Maintainer: Debian QEMU Team <pkg-qemu-devel@lists.alioth.debian.org>

-----BEGIN PGP SIGNATURE-----

iQIzBAEBCgAdFiEEf+ebRFcoyOoAQoOeRbznW4QLH2kFAmq6SosACgkQRbznW4QL
H2ljIA/+IRX2zLQ6MnL+wXVCKwgt0YCxF7qj3/lBmE3gNIg83kWMpQhv3J4rH/ZI
DIEK+RVKVrGxkqzFbQNC0JTKZiC4/6IBfbtNBOKolU/fFzNwcJP3ValrCBvOnfzg
7eeu5tQUz+K0XER1RMEF02/RRJatSGazYVmHoY2VSefYjaO2zLJPr7lHJXJKa8+o
LAeCVkBj6Hpg+t6Sp8O1rnEZKXN+gGomODUzPtBPTqqdL2bSsoKgmdtbXztz3faM
uZumrDQAqdXG4K1uID46m4cx5KZVx1IgLNUm7LzIBCdkhHyBLVjcaQHuY6jb0YU+
kw2tIjkRi20hE1mz/AyowFSZLCyATApogA0ywjQQOKcOrU4VOpAxvv2xoo+e8G2J
50Nc9orPpL/d9opcC8nWhVTbAtAt75hxoe8LEIIW3s2INpQHVLGpaMf4Rlqx6iFX
1TiPlVXpPiJW+cnWJ5MyPCauza/Va7ATFFCPmHsFm9z1nvC2NpREkHtQako8P9mm
Quq4IVdFo46LZzTXOjWrBdnDK7R491Qztzo0QWncX8imSWCyAx2nFobl1O8n4UkA
3pXuSYPuTa5FPuGDn30gvHtU3iJwNNHaFOM/2asjvZSbJl/L0LJ7/o4g6+l3jOtf
uIqL/XzNtwggB1jTN28D2wtxcdswOfDXB/7JuCD7c/B6E1mb4fQ=
=XCRr
-----END PGP SIGNATURE-----
