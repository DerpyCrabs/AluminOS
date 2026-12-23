"""Prepare the guest-only NVIDIA reference. Run this once on the x86 build host.

The package archives are pinned to the Arch Linux versions used on Mind.
Nothing is installed, loaded or registered with DKMS on the host.
"""

import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tarfile


VERSION = "615.78.08"
WORK = Path.home() / "Projects/a2000-linux" / f"nvidia-{VERSION}"
PAYLOAD = WORK / "payload"
SOURCE = PAYLOAD / f"usr/src/nvidia-{VERSION}"
DEV_BUILD = WORK / "kbuild-dev"
NVAPI_ARCHIVE = WORK / "dxvk-nvapi-v0.9.3.tar.gz"
NVAPI_SHA256 = "284033c38e463ba31d40466d650d0c411df6f64bbf8ed3d19c9ca0cadf31dfd3"
PACKAGES = (
    ("nvidia-open-dkms", VERSION, "1f26719837ceceb9c899702870275e445e22cfa29e3410e0cc93b52fd3f3d30e"),
    ("nvidia-utils", VERSION, "c437ec64cfd4cfba5b8f51641553ec283ec111e14471f4f3a8927c2e3aee8673"),
    ("egl-gbm", "1.1.4", "a05b572db0397e79e757d8177fd015016e78c7afc7f9c2e3631bc61ca38479e9"),
    ("egl-wayland2", "1.0.2", "a891ac3f6c459185a54d463b87fc8924600893fd78d08b6e8bcd4a6b778c8d01"),
)


def verified_download(archive, url, expected):
    candidate = archive
    if not archive.exists():
        candidate = archive.with_name(archive.name + ".part")
        subprocess.run(["curl", "--fail", "--location", "--proto", "=https",
                        "--output", candidate, url], check=True)
    with candidate.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != expected:
            raise RuntimeError(f"Incorrect SHA-256 for {candidate}")
    if candidate != archive:
        candidate.replace(archive)


def vulkaninfo():
    """Khronos 1.4.363.0 plus its fix for failed optional display queries.

    The distribution tool destroys the instance before its still-live device
    on a VK_KHR_display error. Keep the error visible on both RM backends.
    """
    work = WORK / "vulkan-tools"
    work.mkdir(parents=True, exist_ok=True)
    fix = "92c02ba9847abc3630b28b536d5af5ba627394f0"
    build = work / fix
    binary = build / "vulkaninfo/vulkaninfo"
    if binary.is_file():
        return binary
    tar = work / "tools.tar.gz"
    patch = work / "display.patch"
    verified_download(tar,
        "https://codeload.github.com/KhronosGroup/Vulkan-Tools/tar.gz/refs/tags/vulkan-sdk-1.4.363.0",
        "6cbeb83294434e636a0c78760f1a6dfe3e50c1bab0cffa154603ce73e70508f1")
    verified_download(patch, f"https://github.com/KhronosGroup/Vulkan-Tools/commit/{fix}.patch",
        "b4fa6b6479f04ab6f43961d1b37b4f790ac25d68cd73f9e132ccc1b3083591bf")
    source = work / "source"
    source.mkdir(exist_ok=True)
    subprocess.run(["tar", "-xf", tar, "--strip-components=1", "-C", source], check=True)
    subprocess.run(["patch", "--batch", "--forward", "-p1", "-i", patch], cwd=source, check=True)
    subprocess.run(["cmake", "-GNinja", "-S", source, "-B", build,
                    "-DCMAKE_BUILD_TYPE=Release", "-DUPDATE_DEPS=OFF", "-DBUILD_CUBE=OFF",
                    "-DBUILD_ICD=OFF", "-DBUILD_TESTS=OFF", "-DBUILD_WERROR=OFF"], check=True)
    subprocess.run(["cmake", "--build", build, "--target", "vulkaninfo"], check=True)
    return binary


def prepare():
    for folder in (PAYLOAD, WORK / "packages", WORK / "tmp"):
        folder.mkdir(parents=True, exist_ok=True)
    for name, version, expected in PACKAGES:
        archive = WORK / "packages" / f"{name}-{version}-1-x86_64.pkg.tar.zst"
        url = f"https://archive.archlinux.org/packages/{name[0]}/{name}/{archive.name}"
        verified_download(archive, url, expected)
        subprocess.run(["bsdtar", "-xf", archive, "-C", PAYLOAD, "usr/"], check=True)
    subprocess.run(["nice", "-n", "16", "make", "-C", SOURCE, "-j4", "LLVM=1",
                    "CC=clang", "LD=ld.lld", "IGNORE_PREEMPT_RT_PRESENCE=1",
                    f"KERNEL_UNAME={os.uname().release}", "modules"],
                   env={**os.environ, "TMPDIR": str(WORK / "tmp")}, check=True)


def prepare_dev(linux_src: Path, linux_build: Path, release: str, *, log=None):
    """Build the open KMD against the same dev kernel tree used for Nova."""
    import shutil

    symvers = linux_build / "Module.symvers"
    if not symvers.is_file():
        raise RuntimeError(f"Missing {symvers}, build the dev kernel first")
    expected = ("nvidia", "nvidia-modeset", "nvidia-drm", "nvidia-uvm")
    if all((DEV_BUILD / f"{name}.ko").is_file() for name in expected):
        try:
            built = list(modules(release, module_dir=DEV_BUILD))
            if all(m.stat().st_mtime >= symvers.stat().st_mtime for m in built):
                return
        except RuntimeError:
            pass
    if DEV_BUILD.exists():
        shutil.rmtree(DEV_BUILD)
    ignore = shutil.ignore_patterns(
        "*.o", "*.ko", "*.mod", "*.mod.c", "*.cmd", "*.d", "*.symvers",
        "modules.order", ".tmp_versions",
    )
    shutil.copytree(SOURCE / "kernel-open", DEV_BUILD, symlinks=True, ignore=ignore)
    if (DEV_BUILD / "conftest").is_dir():
        shutil.rmtree(DEV_BUILD / "conftest")
    # Point the OS-agnostic binary object symlinks back to SOURCE so kbuild
    # works outside the original package tree without clobbering stock modules.
    for rel in ("nvidia/nv-kernel.o_binary", "nvidia-modeset/nv-modeset-kernel.o_binary"):
        target = (SOURCE / "kernel-open" / rel).resolve(strict=True)
        link = DEV_BUILD / rel
        if link.is_symlink() or link.exists():
            link.unlink()
        link.symlink_to(target)
    (WORK / "tmp").mkdir(parents=True, exist_ok=True)
    subprocess.run([
        "make", "-C", DEV_BUILD, f"-j{os.environ.get('JOBS', '8')}",
        "LLVM=1", "CC=clang", "LD=ld.lld", "KCFLAGS=-O3", "IGNORE_PREEMPT_RT_PRESENCE=1",
        f"SYSSRC={linux_src}", f"SYSOUT={linux_build}", "modules",
    ], env={**os.environ, "TMPDIR": str(WORK / "tmp")},
       stdout=log, stderr=subprocess.STDOUT if log else None, check=True)


def modules(release: str, *, module_dir: Path | None = None):
    """Verify the open KMD matches both this guest's kernel and the ICD."""
    base = module_dir or (SOURCE / "kernel-open")
    for name in ("nvidia", "nvidia-modeset", "nvidia-drm", "nvidia-uvm"):
        module = base / f"{name}.ko"
        if not module.is_file():
            raise RuntimeError(f"Missing {module}, prepare it with {__file__}")
        vermagic = subprocess.check_output(["modinfo", "-F", "vermagic", module], text=True)
        if vermagic.split()[0] != release:
            raise RuntimeError(f"Wrong kernel for {module}, rebuild for {release}")
        # nvidia-uvm has no MODULE_VERSION of its own.
        if name != "nvidia-uvm":
            version = subprocess.check_output(["modinfo", "-F", "version", module], text=True)
            if version.strip() != VERSION:
                raise RuntimeError(f"Wrong NVIDIA driver version for {module}")
        yield module


def cuda_runtime():
    """R615 Driver API and its dlopen targets for PTX JIT on Ampere."""
    lib = PAYLOAD / "usr/lib"
    for name in ("libcuda.so.1", "libnvidia-ptxjitcompiler.so.1",
                 f"libnvidia-gpucomp.so.{VERSION}", "libnvidia-nvvm.so.4",
                 "libnvidia-nvvm70.so.4"):
        yield lib / name


def dlss_runtime():
    """R615 NGX, Optical Flow and CUDA JIT runtime libraries for DLSS."""
    yield from cuda_runtime()
    lib = PAYLOAD / "usr/lib"
    for name in ("libnvidia-ngx.so.1", "libnvidia-opticalflow.so.1", "libnvcuvid.so.1"):
        yield lib / name


def dlss_wine_dlls(dest: Path):
    """Install verified dxvk-nvapi and NVIDIA Wine NGX DLLs into the guest."""
    if not NVAPI_ARCHIVE.is_file():
        raise RuntimeError(f"Missing {NVAPI_ARCHIVE}")
    with NVAPI_ARCHIVE.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != NVAPI_SHA256:
            raise RuntimeError(f"Incorrect SHA-256 for {NVAPI_ARCHIVE}")
    dest.mkdir(parents=True, exist_ok=True)
    with tarfile.open(NVAPI_ARCHIVE, "r:gz") as tar:
        for dll in ("nvapi64.dll", "nvofapi64.dll"):
            member = next((m for m in tar.getmembers()
                           if m.isfile() and m.name.lstrip("./") == f"x64/{dll}"), None)
            if member is None:
                raise RuntimeError(f"Missing x64/{dll} in {NVAPI_ARCHIVE}")
            with tar.extractfile(member) as src:
                (dest / dll).write_bytes(src.read())
    wine_dir = PAYLOAD / "usr/lib/nvidia/wine"
    for dll in ("nvngx.dll", "_nvngx.dll"):
        src = wine_dir / dll
        if not src.is_file():
            raise RuntimeError(f"Missing {src}")
        shutil.copyfile(src, dest / dll)


def video_runtime():
    """R615 NVENC and NVDEC (CUVID) user-mode video codec libraries."""
    lib = PAYLOAD / "usr/lib"
    for name in ("libnvcuvid.so.1", "libnvidia-encode.so.1"):
        yield lib / name


def vulkan_runtime():
    """R615 Vulkan ICD runtime without nvidia-drm_gbm.so (so GBM/EGL/GLX route through Mesa Zink)."""
    lib = PAYLOAD / "usr/lib"
    yield PAYLOAD / "usr/bin/nvidia-smi"
    for name in ("libEGL_nvidia.so.0", "libGLESv2_nvidia.so.2", "libnvidia-ml.so.1",
                 "libnvidia-allocator.so.1", "libcuda.so.1"):
        yield lib / name
    for name in ("eglcore", "glcore", "glsi", "glvkspirv", "gpucomp", "present", "rtcore", "tls"):
        yield lib / f"libnvidia-{name}.so.{VERSION}"


def runtime():
    """Include the Vulkan compiler, WSI, NVML and GBM backends loaded via dlopen."""
    lib = PAYLOAD / "usr/lib"
    yield PAYLOAD / "usr/bin/nvidia-smi"
    for name in ("libEGL_nvidia.so.0", "libGLESv2_nvidia.so.2", "libnvidia-ml.so.1",
                 "libnvidia-allocator.so.1", "gbm/nvidia-drm_gbm.so", "libcuda.so.1",
                 "libnvidia-egl-gbm.so.1", "libnvidia-egl-wayland2.so.1"):
        yield lib / name
    for name in ("eglcore", "glcore", "glsi", "glvkspirv", "gpucomp", "present", "rtcore", "tls"):
        yield lib / f"libnvidia-{name}.so.{VERSION}"


if __name__ == "__main__":
    prepare()
