"""Build the A2000 Linux guest on Mind without privileges or a host root share."""

import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sysconfig
import tempfile

import nvidia


HERE = Path(__file__).resolve().parent
NOVA = Path.home() / "Projects/a2000-linux"
BASE = """bash basename cat dmesg grep ln mkdir modprobe mount readlink sleep stty
          sync tail umount uname""".split()
DESKTOP = """cmp date foot grim install jq ls seatd sway swaybar swaymsg
             timeout udevadm""".split()


def copy(root: Path, src: Path, dest: str | Path | None = None):
    target = root / (dest or str(src).lstrip("/"))
    target.parent.mkdir(parents=True, exist_ok=True)
    if src.is_dir():
        shutil.copytree(src, target, symlinks=True)
    else:
        shutil.copyfile(src, target)
        target.chmod(0o755 if os.access(src, os.X_OK) else 0o644)


def compile_compute(dest: Path):
    source = HERE / "check-nvk.comp"
    if compiler := shutil.which("glslangValidator"):
        command = [compiler, "-V"]
    elif compiler := shutil.which("glslc"):
        command = [compiler]
    else:
        raise RuntimeError("nova-kms requires glslangValidator or glslc on the build host")
    subprocess.run([*command, "-o", dest, source], check=True)


def nvk_icd(driver: str) -> Path:
    """Use exactly the two artifacts produced by the pinned Mesa build."""
    import nvk
    return nvk.BUILD / {"nouveau": nvk.STOCK, "nova-kms": nvk.ICD}[driver]


def nvidia_icd() -> Path:
    return nvidia.PAYLOAD / "usr/lib/libGLX_nvidia.so.0"


def vulkan(root: Path, driver: str, cyberpunk: bool) -> Path:
    """Keep Sway and Wine on the same ICD and return it for the dependency walk."""
    if driver == "nvidia":
        path = "usr/share/vulkan/icd.d/nvidia_icd.json"
        manifest = nvidia.PAYLOAD / path
        icd = nvidia_icd()
        if json.loads(manifest.read_text())["ICD"]["library_path"] != icd.name:
            raise RuntimeError("Unexpected NVIDIA Vulkan ICD")
        copy(root, manifest, path)
        copy(root, manifest, "a2000/benchmark.json")
        return icd
    distro = Path("/usr/share/vulkan/icd.d/nouveau_icd.json")
    if driver == "nouveau" and not cyberpunk:
        copy(root, distro)
        return Path("/usr/lib/libvulkan_nouveau.so")
    import nvk
    # Building only the ICD skips Meson's install_data. Include this exact
    # checkout's engine defaults (notably 4-byte SSBO alignment for vkd3d).
    copy(root, nvk.SOURCE / "src/nouveau/vulkan/00-nvk-defaults.conf",
         "usr/local/share/drirc.d/00-nvk-defaults.conf")
    pinned = nvk_icd(driver)
    manifest = json.dumps({
        "file_format_version": "1.0.0",
        "ICD": {"api_version": "1.3.0", "library_path": f"/usr/lib/{pinned.name}"},
    })
    desktop = root / ("a2000/nova.json" if driver == "nova-kms" else distro.relative_to("/"))
    desktop.parent.mkdir(parents=True, exist_ok=True)
    desktop.write_text(manifest)
    if cyberpunk:
        (root / "a2000/benchmark.json").write_text(manifest)
    return pinned


def programs(root: Path, driver: str, *, cyberpunk=False, trace_icd=False, vendor_game=False, cuda=False, mixed=False, dlss=False, ecosystem=False):
    # Keep kernel selection separate from the ICD under test.
    userspace = "nvidia" if trace_icd or vendor_game or cuda else driver
    need_nvidia = userspace == "nvidia" or mixed or ecosystem
    need_nvk = userspace == "nova-kms" or mixed or ecosystem
    icds = set()
    diagnostic = root / "a2000/check-vram"
    files = [Path("/usr/bin") / name for name in (*BASE, "setpriv", "python3")]
    if driver != "nova" and not cuda:
        if mixed or ecosystem:
            for kind in ("nvidia", "nova-kms"):
                icd = vulkan(root, kind, False)
                icds.add(icd)
                files.append(icd)
        else:
            icd = vulkan(root, userspace, cyberpunk)
            icds.add(icd)
            files.append(icd)
        tools = ("install", "ls", "strace", "timeout") if trace_icd else DESKTOP
        files += [Path("/usr/bin") / name for name in tools]
        files.append(Path("/usr/lib/libnss_files.so.2"))
    if driver == "nouveau":
        files += [Path("/usr/bin/vkcube"), Path("/usr/bin/vulkaninfo")]
        # ICD, GBM and EGL libraries are opened at runtime, outside DT_NEEDED.
        files += [Path("/usr/lib") / name for name in (
            "libvulkan.so.1", "gbm/dri_gbm.so",
            "dri/nouveau_dri.so", "libEGL_mesa.so.0",
        )]
        copy(root, HERE / "timings.py", "a2000/timings.py")
    elif need_nvidia:
        files += [Path("/usr/bin") / name for name in ("chown", "chmod", "mknod")]
        if cuda:
            files += [Path("/usr/bin/install"), Path("/usr/lib/libnss_files.so.2")]
            files.extend(nvidia.cuda_runtime())
        else:
            files.append(nvidia.vulkaninfo() if trace_icd or vendor_game or mixed or ecosystem else Path("/usr/bin/vulkaninfo"))
            files += [Path("/usr/lib") / name for name in (
                "libvulkan.so.1", "libGLX.so.0", "libEGL.so.1", "libGLESv2.so.2",
                "libgbm.so.1", "libnvidia-egl-wayland.so.1", "libX11-xcb.so.1",
            )]
            files.extend(nvidia.runtime())
            if mixed or ecosystem:
                files.extend(nvidia.cuda_runtime())
            if ecosystem:
                files.extend(nvidia.video_runtime())
                files += [
                    nvidia.PAYLOAD / "usr/bin/nvidia-smi",
                    nvidia.PAYLOAD / "usr/lib/libnvidia-ml.so.615.78.08",
                ]
                files += [Path("/usr/bin") / name for name in (
                    "Xwayland", "xkbcomp", "glxinfo", "eglinfo", "glxgears", "es2gears_wayland", "ffmpeg", "sensors",
                )]
                files += [Path("/usr/lib") / name for name in (
                    "dri/libdril_dri.so", "libEGL_mesa.so.0", "libGLX_mesa.so.0",
                    "gbm/dri_gbm.so", "libGL.so.1",
                )]
            if dlss:
                files.extend(nvidia.dlss_runtime())
        if not trace_icd and not vendor_game:
            subprocess.run(["rustc", "--edition=2021", "-O", "-C", "strip=symbols",
                            "-L", f"native={nvidia.PAYLOAD}/usr/lib", HERE / "check-vram.rs",
                            "-o", diagnostic], check=True)
            files.append(diagnostic)
    if driver in ("nova", "nova-kms"):
        if not need_nvidia:
            files += [Path("/usr/bin") / name for name in ("chown", "chmod")]
        files.append(Path("/usr/lib/libdrm.so.2"))
        copy(root, HERE / "check-render.py", "a2000/check-render.py")
    if trace_icd or need_nvk:
        import graphics
        graphics.install(root)
    if need_nvk:
        files += [Path("/usr/bin/vkcube"), Path("/usr/lib/libvulkan.so.1")]
        files += [Path("/usr/lib") / name for name in (
            "libSDL3.so.0", "libwayland-client.so.0", "libwayland-cursor.so.0",
            "libwayland-egl.so.1", "libxkbcommon.so.0",
        )]
        copy(root, HERE / "check-nvk.py", "a2000/check-nvk.py")
        if not mixed and not ecosystem:
            import arcade
            arcade.install(root)
        import video
        video.install(root)
        compile_compute(root / "a2000/check-nvk.spv")
    stdlib = Path(sysconfig.get_path("stdlib"))
    for name in ("_ctypes", "_struct", "fcntl", "mmap"):
        files.append(next((stdlib / "lib-dynload").glob(f"{name}.*.so")))
    for file in stdlib.glob("*.py"):
        copy(root, file)
    for directory in ("encodings", "ctypes", "sysconfig", "importlib", "collections"):
        for file in (stdlib / directory).glob("*.py"):
            copy(root, file)
    files = list(dict.fromkeys(files))
    libs = set()
    for path in files:
        dest = f"usr/lib/{path.name}" if path in icds else None
        if (trace_icd or vendor_game or mixed or ecosystem) and path.name == "vulkaninfo":
            dest = "usr/bin/vulkaninfo"
        env = {"PATH": "/usr/bin", "LC_ALL": "C"}
        if need_nvidia and (path == diagnostic or path.is_relative_to(nvidia.PAYLOAD)):
            env["LD_LIBRARY_PATH"] = str(nvidia.PAYLOAD / "usr/lib")
            if path != diagnostic:
                dest = path.relative_to(nvidia.PAYLOAD)
        if path != diagnostic:
            copy(root, path, dest)
        # Keep the loader's SONAME, even if the package installs a symlink.
        deps = subprocess.check_output(["ldd", path], text=True, env=env)
        if "not found" in deps:
            raise RuntimeError(f"unresolved dependency of {path}: {deps}")
        for name in re.findall(r"^\s*(?:\S+ => )?(/\S+) \(", deps, re.M):
            lib = Path(name)
            lib = lib.parent.resolve() / lib.name
            if need_nvidia and lib.resolve().is_relative_to(nvidia.PAYLOAD / "usr/lib"):
                if lib not in files:
                    raise RuntimeError(f"Unpackaged NVIDIA dependency {lib}")
                continue
            if not lib.resolve().is_relative_to("/usr/lib"):
                raise RuntimeError(f"unexpected library source {lib}")
            libs.add(lib)
    for lib in libs:
        copy(root, lib)


def desktop_data(root: Path, driver: str):
    copy(root, HERE / "sway.conf", "a2000/sway.conf")
    (root / "usr/lib/systemd").mkdir(exist_ok=True)
    (root / "usr/lib/systemd/systemd-udevd").symlink_to("../../bin/udevadm")
    for rule in ("60-drm", "60-input-id", "71-seat"):
        copy(root, Path(f"/usr/lib/udev/rules.d/{rule}.rules"))
    (root / "usr/lib/udev/rules.d/50-guest.rules").write_text(
        'SUBSYSTEM=="input", GROUP="input", MODE="0660"\n'
        'SUBSYSTEM=="drm", GROUP="video", MODE="0660"\n'
        'SUBSYSTEM=="drm", KERNEL=="renderD*", GROUP="render", MODE="0660"\n'
        'SUBSYSTEM=="nova-rm", GROUP="render", MODE="0660"\n'
        'SUBSYSTEM=="misc", KERNEL=="nvidia-*", GROUP="render", MODE="0660"\n')
    for data in (
        "lib/locale/C.utf8", "share/X11/locale", "lib/udev/hwdb.bin", "share/libinput", "share/X11/xkb",
        "share/icons/default/index.theme", "share/icons/Adwaita/cursors",
        "share/terminfo/f/foot", "share/terminfo/x/xterm-256color",
    ):
        copy(root, Path("/usr") / data)
    if driver == "nouveau":
        for data in ("share/glvnd/egl_vendor.d/50_mesa.json",
                     "share/licenses/vulkan-nouveau/license.rst"):
            copy(root, Path("/usr") / data)
    for font in Path("/usr/share/fonts/TTF").glob("DejaVuSansMono*.ttf"):
        copy(root, font)
    (root / "etc/fonts").mkdir()
    (root / "etc/fonts/fonts.conf").write_text(
        '<fontconfig><dir>/usr/share/fonts</dir><cachedir prefix="xdg">fontconfig</cachedir>'
        '</fontconfig>\n')


def guest(root: Path, driver: str, *, cyberpunk=False, icd=False, vendor_game=False, cuda=False, mixed=False, dlss=False, ecosystem=False):
    for directory in "dev proc sys run root tmp var etc usr/bin usr/lib".split():
        (root / directory).mkdir(parents=True, exist_ok=True)
    for link, dest in {
        "bin": "usr/bin", "sbin": "usr/bin", "usr/bin/sh": "bash",
        "lib": "usr/lib", "lib64": "usr/lib", "usr/lib64": "lib",
        "init": "a2000/guest-init",
    }.items():
        (root / link).symlink_to(dest)
    copy(root, HERE / "guest-init", "a2000/guest-init")
    (root / "a2000/guest-init").chmod(0o755)
    (root / "etc/passwd").write_text(
        "root:x:0:0:root:/root:/bin/bash\n"
        "guest:x:1000:1000:Guest:/tmp/guest:/bin/bash\n"
        "guest2:x:1001:1001:Guest2:/tmp/guest2:/bin/bash\n")
    (root / "etc/group").write_text(
        "root:x:0:\ntty:x:5:\nvideo:x:44:guest,guest2\nrender:x:109:guest,guest2\n"
        "input:x:110:guest,guest2\nguest:x:1000:\nguest2:x:1001:\n")
    (root / "etc/nsswitch.conf").write_text("passwd: files\ngroup: files\n")
    (root / "etc/mtab").symlink_to("/proc/self/mounts")
    programs(root, driver, cyberpunk=cyberpunk, trace_icd=icd, vendor_game=vendor_game, cuda=cuda, mixed=mixed, dlss=dlss, ecosystem=ecosystem)
    if ecosystem:
        zink = root / "usr/lib/dri/zink_dri.so"
        if not zink.exists() and not zink.is_symlink():
            zink.symlink_to("libdril_dri.so")
        copy(root, Path("/usr/share/glvnd/egl_vendor.d/50_mesa.json"))
        for link, target in (
            ("usr/lib/libnvidia-encode.so", "libnvidia-encode.so.1"),
            ("usr/lib/libnvcuvid.so", "libnvcuvid.so.1"),
        ):
            dest = root / link
            if not dest.exists() and not dest.is_symlink():
                dest.symlink_to(target)
    if dlss or ecosystem:
        for link, target in (
            ("usr/lib/libnvidia-ml.so.1", "libnvidia-ml.so.615.78.08"),
            ("usr/lib/libnvidia-ml.so", "libnvidia-ml.so.1"),
        ):
            dest = root / link
            if not dest.exists() and not dest.is_symlink():
                dest.symlink_to(target)
    if dlss:
        for link, target in (
            ("usr/lib/libnvidia-ngx.so", "libnvidia-ngx.so.1"),
            ("usr/lib/libnvidia-opticalflow.so", "libnvidia-opticalflow.so.1"),
        ):
            dest = root / link
            if not dest.exists() and not dest.is_symlink():
                dest.symlink_to(target)
    if driver != "nova" and not icd and not cuda:
        desktop_data(root, "nvidia" if (vendor_game or mixed or ecosystem) else driver)
    if cuda:
        (root / "ai").mkdir(exist_ok=True)
        for name in ("nvidia-utils", "nvidia-open-dkms"):
            copy(root, nvidia.PAYLOAD / "usr/share/licenses" / name, f"usr/share/licenses/{name}")
    elif driver == "nvidia" or icd or vendor_game or mixed or ecosystem:
        for data in ("glvnd/egl_vendor.d/10_nvidia.json",
                     "egl/egl_external_platform.d/09_nvidia_wayland2.json",
                     "egl/egl_external_platform.d/15_nvidia_gbm.json",
                     "licenses/nvidia-utils", "licenses/nvidia-open-dkms",
                     "licenses/egl-gbm", "licenses/egl-wayland2"):
            copy(root, nvidia.PAYLOAD / "usr/share" / data, f"usr/share/{data}")
        copy(root, Path("/usr/share/egl/egl_external_platform.d/10_nvidia_wayland.json"))
        copy(root, Path("/usr/share/licenses/egl-wayland"))


def kernel(root: Path, driver: str, *, dev_kernel: bool = False):
    modules = root / "usr/lib/modules"
    if driver in ("nouveau", "nvidia") and not dev_kernel:
        version = os.uname().release
        source = Path("/usr/lib/modules") / version
        image = source / "vmlinuz"
        for name in ("modules.builtin", "modules.builtin.modinfo", "modules.order"):
            copy(root, source / name)
        gpu = ("nouveau",) if driver == "nouveau" else ("drm_display_helper", "drm_ttm_helper", "video")
        for name in (*gpu, "virtio_pci", "9pnet_virtio", "9p", "virtio_input", "evdev", "atkbd", "ntsync"):
            deps = subprocess.check_output(
                ["modprobe", "-C", "/dev/null", "--show-depends", name], text=True)
            for line in deps.splitlines():
                action, path, *_ = line.split()
                if action == "builtin":
                    continue
                module = Path(path).resolve()
                if action != "insmod" or not module.is_relative_to(source):
                    raise RuntimeError(f"unexpected module entry {line}")
                copy(root, module)
        if driver == "nvidia":
            for module in nvidia.modules(version):
                copy(root, module, f"usr/lib/modules/{version}/updates/{module.name}")
            for tag in ("gsp", "ucodes"):
                fw = f"usr/lib/firmware/nvidia/{nvidia.VERSION}/{tag}_ga10x.bin"
                copy(root, nvidia.PAYLOAD / fw, fw)
        else:
            for chip in ("ga102", "ga106"):
                copy(root, Path("/usr/lib/firmware/nvidia") / chip)
            copy(root, Path("/usr/share/licenses/linux-firmware-nvidia/LICENCE.nvidia"))
    elif driver == "nvidia" and dev_kernel:
        image = NOVA / "build/arch/x86/boot/bzImage"
        version = (NOVA / "build/include/config/kernel.release").read_text().strip()
        shutil.copytree(NOVA / "modules/lib/modules" / version, modules / version,
                        symlinks=True,
                        ignore=shutil.ignore_patterns("build", "source", "nova_core.ko*", "nova_drm.ko*"))
        for module in nvidia.modules(version, module_dir=nvidia.DEV_BUILD):
            copy(root, module, f"usr/lib/modules/{version}/updates/{module.name}")
        for tag in ("gsp", "ucodes"):
            fw = f"usr/lib/firmware/nvidia/{nvidia.VERSION}/{tag}_ga10x.bin"
            copy(root, nvidia.PAYLOAD / fw, fw)
    else:
        image = NOVA / "build/arch/x86/boot/bzImage"
        version = (NOVA / "build/include/config/kernel.release").read_text().strip()
        shutil.copytree(NOVA / "modules/lib/modules" / version, modules / version,
                        symlinks=True, ignore=shutil.ignore_patterns("build", "source"))
        fw = HERE.parents[1] / "target/nvidia/firmware/615.78.08"
        subprocess.run([HERE / "firmware.sh", fw], check=True)
        for tag in ("booter_load", "booter_unload", "bootloader", "gsp", "ucodes"):
            copy(root, fw / f"{tag}-615.78.08.bin", f"usr/lib/firmware/nvidia/ga106/615.78.08/{tag}.bin")
        copy(root, fw / "LICENSE", "usr/lib/firmware/nvidia/ga106/615.78.08/LICENSE")
    # Rebuild metadata for the exact module subset. Never import host modprobe.d.
    subprocess.run(["depmod", "-C", "/dev/null", "-b", root, version], check=True)
    return image


def build(out: Path, driver: str, *, cyberpunk=False, vram=False, icd=False, vendor_game=False, cuda=False, mixed=False, dlss=False, ecosystem=False, dev_kernel=False):
    if driver not in ("nova", "nova-kms", "nouveau", "nvidia"):
        raise ValueError(f"unknown driver {driver}")
    if dev_kernel and driver != "nvidia":
        raise ValueError("dev_kernel override only applies to the NVIDIA reference driver")
    if ecosystem and (driver != "nova-kms" or cyberpunk or vram or icd or vendor_game or cuda or mixed or dlss):
        raise ValueError("Ecosystem diagnostic requires standalone Nova KMS")
    if dlss and (not cyberpunk or (driver != "nvidia" and not vendor_game) or vram or icd or cuda or mixed):
        raise ValueError("DLSS requires Cyberpunk with the NVIDIA Vulkan ICD")
    if mixed and (driver != "nova-kms" or cyberpunk or vram or icd or vendor_game or cuda):
        raise ValueError("Mixed multi-ICD diagnostic requires standalone Nova KMS")
    if cuda and (driver not in ("nova-kms", "nvidia") or cyberpunk or vram or icd or vendor_game):
        raise ValueError("CUDA requires standalone NVIDIA or Nova KMS")
    if vendor_game and (driver != "nova-kms" or not cyberpunk or vram or icd):
        raise ValueError("R615 game requires Nova KMS and Cyberpunk")
    if vram and (driver != "nvidia" or cyberpunk):
        raise ValueError("VRAM diagnostic requires the standalone NVIDIA guest")
    if icd and (driver not in ("nova-kms", "nvidia") or cyberpunk or vram):
        raise ValueError("ICD diagnostic requires standalone NVIDIA or Nova KMS")
    if driver == "nvidia" and not (cyberpunk or vram or icd or cuda):
        raise ValueError("NVIDIA reference requires Cyberpunk or a diagnostic")
    if driver == "nova" and cyberpunk:
        raise ValueError("Cyberpunk requires a KMS driver")
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        root = Path(tmp) / "root"
        guest(root, driver, cyberpunk=cyberpunk, icd=icd, vendor_game=vendor_game, cuda=cuda, mixed=mixed, dlss=dlss, ecosystem=ecosystem)
        if cyberpunk:
            import game
            game.install(root, dlss=dlss)
        image = kernel(root, driver, dev_kernel=dev_kernel)
        names = b"".join(os.fsencode(p.relative_to(root)) + b"\0" for p in sorted(root.rglob("*")))
        archive = Path(tmp) / "initramfs.zst"
        with archive.open("wb") as stream, subprocess.Popen(
            ["zstd", "-q", "-T2", "-3"], stdin=subprocess.PIPE, stdout=stream
        ) as compressor:
            subprocess.run(["cpio", "--quiet", "-o", "-0", "-H", "newc", "--owner=0:0"],
                           cwd=root, input=names, stdout=compressor.stdin, check=True)
            compressor.stdin.close()
            if compressor.wait():
                raise RuntimeError("initramfs compression failed")
        shutil.copyfile(image, out / "vmlinuz")
        archive.replace(out / "initramfs.zst")


if __name__ == "__main__":
    import unittest
    from unittest.mock import patch

    class ImageTests(unittest.TestCase):
        def test_distribution_kernels_package_wine_sync_device(self):
            module = Path("/usr/lib/modules") / os.uname().release / "kernel/drivers/misc/ntsync.ko.zst"
            for driver in ("nouveau", "nvidia"):
                with self.subTest(driver=driver), tempfile.TemporaryDirectory() as tmp, \
                        patch("__main__.copy") as install, patch.object(nvidia, "modules", return_value=[]), \
                        patch.object(subprocess, "check_output") as deps, patch.object(subprocess, "run"):
                    root = Path(tmp)
                    deps.side_effect = lambda cmd, **kw: f"insmod {module}\n" if cmd[-1] == "ntsync" else ""
                    kernel(root, driver)
                    install.assert_any_call(root, module)

        def test_benchmark_uses_same_mesa_build_for_both_drivers(self):
            for driver, library, desktop in (
                ("nouveau", "src/nouveau/vulkan/libvulkan_nouveau.so", "usr/share/vulkan/icd.d/nouveau_icd.json"),
                ("nova-kms", "libvulkan_nova.so", "a2000/nova.json"),
            ):
                with self.subTest(driver=driver), tempfile.TemporaryDirectory() as tmp:
                    root = Path(tmp)
                    (root / "a2000").mkdir()
                    import nvk
                    with patch("__main__.copy") as install:
                        src = vulkan(root, driver, True)
                    install.assert_called_once_with(root, nvk.SOURCE / "src/nouveau/vulkan/00-nvk-defaults.conf",
                                                    "usr/local/share/drirc.d/00-nvk-defaults.conf")
                    self.assertEqual(src, NOVA / "mesa-nvk" / library)
                    manifest = (root / "a2000/benchmark.json").read_text()
                    self.assertEqual(manifest, (root / desktop).read_text())
                    self.assertEqual(json.loads(manifest)["ICD"]["library_path"], f"/usr/lib/{src.name}")

        def test_desktop_keeps_distribution_nouveau(self):
            with tempfile.TemporaryDirectory() as tmp, patch("__main__.copy") as install:
                root = Path(tmp)
                self.assertEqual(vulkan(root, "nouveau", False), Path("/usr/lib/libvulkan_nouveau.so"))
                install.assert_called_once_with(root, Path("/usr/share/vulkan/icd.d/nouveau_icd.json"))
                self.assertFalse((root / "a2000/benchmark.json").exists())

        def test_nvidia_preserves_vendor_icd_and_rejects_mesa(self):
            with tempfile.TemporaryDirectory() as tmp, patch.object(nvidia, "PAYLOAD", Path(tmp)):
                root = Path(tmp) / "guest"
                manifest = Path("usr/share/vulkan/icd.d/nvidia_icd.json")
                (nvidia.PAYLOAD / manifest).parent.mkdir(parents=True)
                for library in ("libGLX_nvidia.so.0", "libvulkan_nouveau.so"):
                    data = json.dumps({"ICD": {"api_version": "1.4.351", "library_path": library}})
                    (nvidia.PAYLOAD / manifest).write_text(data)
                    if library == "libGLX_nvidia.so.0":
                        self.assertEqual(vulkan(root, "nvidia", True), nvidia.PAYLOAD / "usr/lib" / library)
                        self.assertEqual((root / manifest).read_text(), data)
                        self.assertEqual((root / "a2000/benchmark.json").read_text(), data)
                    else:
                        with self.assertRaisesRegex(RuntimeError, "Unexpected NVIDIA Vulkan ICD"):
                            vulkan(root, "nvidia", True)
                with self.assertRaisesRegex(ValueError, "requires Cyberpunk"):
                    build(root, "nvidia")
                for driver in ("nova", "nova-kms", "nouveau"):
                    with self.assertRaisesRegex(ValueError, "VRAM diagnostic"):
                        build(root, driver, vram=True)
                with self.assertRaisesRegex(ValueError, "VRAM diagnostic"):
                    build(root, "nvidia", vram=True, cyberpunk=True)

        def test_nvidia_matching_modules(self):
            with tempfile.TemporaryDirectory() as tmp, patch.object(nvidia, "SOURCE", Path(tmp)), \
                    patch.object(subprocess, "check_output") as modinfo:
                folder = nvidia.SOURCE / "kernel-open"
                folder.mkdir()
                names = ["nvidia.ko", "nvidia-modeset.ko", "nvidia-drm.ko", "nvidia-uvm.ko"]
                for name in names:
                    (folder / name).touch()
                modinfo.side_effect = lambda cmd, **kw: ("7.3.1 SMP" if cmd[2] == "vermagic"
                                                        else nvidia.VERSION)
                self.assertEqual([p.name for p in nvidia.modules("7.3.1")], names)
                with self.assertRaisesRegex(RuntimeError, "Wrong kernel"):
                    list(nvidia.modules("7.2.0"))
                modinfo.side_effect = ["7.3.1 SMP", "570"]
                with self.assertRaisesRegex(RuntimeError, "Wrong NVIDIA driver"):
                    list(nvidia.modules("7.3.1"))

        def test_cuda_uses_only_driver_and_jit_on_either_kernel(self):
            for driver in ("nvidia", "nova-kms"):
                with self.subTest(driver=driver), tempfile.TemporaryDirectory() as tmp, \
                        patch("__main__.copy") as install, patch("__main__.vulkan") as vk, \
                        patch.object(subprocess, "check_output", return_value=""), \
                        patch.object(subprocess, "run") as compiler:
                    root = Path(tmp)
                    programs(root, driver, cuda=True)
                    vk.assert_not_called()
                    files = {call.args[1].name for call in install.call_args_list}
                    self.assertTrue({"libcuda.so.1", "libnvidia-ptxjitcompiler.so.1", "install"} <= files)
                    self.assertFalse({"sway", "strace", "libvulkan.so.1", "vulkaninfo", "check-nvk.py"} & files)
                    self.assertEqual("check-render.py" in files, driver == "nova-kms")
                    self.assertIn(HERE / "check-vram.rs", compiler.call_args.args[0])
                    with patch("__main__.guest") as stage, \
                            patch("__main__.kernel", side_effect=StopIteration) as kernel_image, \
                            self.assertRaises(StopIteration):
                        build(root, driver, cuda=True)
                    self.assertTrue(stage.call_args.kwargs["cuda"])
                    kernel_image.assert_called_once_with(stage.call_args.args[0], driver, dev_kernel=False)
                    for other in ("cyberpunk", "vram", "icd", "vendor_game"):
                        with self.assertRaisesRegex(ValueError, "CUDA"):
                            build(root, driver, cuda=True, **{other: True})
            for driver in ("nova", "nouveau"):
                with self.assertRaisesRegex(ValueError, "CUDA"):
                    build(root, driver, cuda=True)

        def test_trace_icd_uses_vendor_userspace_on_either_kernel(self):
            for driver in ("nvidia", "nova-kms"):
                with self.subTest(driver=driver), tempfile.TemporaryDirectory() as tmp, \
                        patch("__main__.copy") as install, \
                        patch("nvidia.vulkaninfo", return_value=Path("/tool/vulkaninfo")) as tool, \
                        patch("graphics.install") as draw, \
                        patch("__main__.vulkan", return_value=nvidia_icd()) as vendor, \
                        patch.object(subprocess, "check_output", return_value=""):
                    root = Path(tmp)
                    programs(root, driver, trace_icd=True)
                    vendor.assert_called_once_with(root, "nvidia", False)
                    draw.assert_called_once_with(root)
                    tool.assert_called_once_with()
                    install.assert_any_call(root, Path("/tool/vulkaninfo"), "usr/bin/vulkaninfo")
                    files = {call.args[1].name for call in install.call_args_list}
                    self.assertTrue({"strace", "vulkaninfo", "libGLX_nvidia.so.0"} <= files)
                    self.assertFalse({"sway", "wine", "vkcube", "check-nvk.py", "check-vram"} & files)
                    self.assertEqual("check-render.py" in files, driver == "nova-kms")
                    with patch("__main__.guest") as stage, \
                            patch("__main__.kernel", side_effect=StopIteration) as kernel_image, \
                            self.assertRaises(StopIteration):
                        build(root, driver, icd=True)
                    stage.assert_called_once_with(stage.call_args.args[0], driver, cyberpunk=False, icd=True, vendor_game=False, cuda=False, mixed=False, dlss=False)
                    kernel_image.assert_called_once_with(stage.call_args.args[0], driver, dev_kernel=False)

        def test_vendor_game_keeps_nova_kms_and_the_desktop(self):
            with tempfile.TemporaryDirectory() as tmp, patch("__main__.copy") as install, \
                    patch("nvidia.vulkaninfo", return_value=Path("/tool/vulkaninfo")), \
                    patch("__main__.vulkan", return_value=nvidia_icd()) as vendor, \
                    patch.object(subprocess, "check_output", return_value=""):
                root = Path(tmp)
                programs(root, "nova-kms", cyberpunk=True, vendor_game=True)
                vendor.assert_called_once_with(root, "nvidia", True)
                files = {call.args[1].name for call in install.call_args_list}
                self.assertTrue({"sway", "vulkaninfo", "check-render.py", "libGLX_nvidia.so.0"} <= files)
                self.assertFalse({"check-nvk.py", "check-vram", "vkcube"} & files)
                for driver in ("nouveau", "nvidia", "nova"):
                    with self.assertRaises(ValueError):
                        build(root, driver, cyberpunk=True, vendor_game=True)
                with self.assertRaises(ValueError):
                    build(root, "nova-kms", vendor_game=True)

        def test_nvidia_dev_kernel_uses_same_bzimage_and_excludes_nova_modules(self):
            with tempfile.TemporaryDirectory() as tmp:
                base = Path(tmp) / "nova"
                rel = "7.4.0-rc7"
                (base / "build/arch/x86/boot").mkdir(parents=True)
                (base / "build/arch/x86/boot/bzImage").write_bytes(b"bz")
                (base / "build/include/config").mkdir(parents=True)
                (base / "build/include/config/kernel.release").write_text(rel + "\n")
                mods = base / "modules/lib/modules" / rel / "kernel/drivers"
                mods.mkdir(parents=True)
                (mods / "ntsync.ko").write_bytes(b"nt")
                (mods / "nova_core.ko").write_bytes(b"nc")
                (mods / "nova_drm.ko").write_bytes(b"nd")
                dev_ko = Path(tmp) / "nvidia.ko"
                dev_ko.write_bytes(b"nv")
                root = Path(tmp) / "root"
                with patch("__main__.NOVA", base), patch("__main__.copy") as install, \
                        patch.object(nvidia, "modules", return_value=[dev_ko]) as nv_mods, \
                        patch.object(subprocess, "run"):
                    img = kernel(root, "nvidia", dev_kernel=True)
                self.assertEqual(img, base / "build/arch/x86/boot/bzImage")
                nv_mods.assert_called_once_with(rel, module_dir=nvidia.DEV_BUILD)
                install.assert_any_call(root, dev_ko, f"usr/lib/modules/{rel}/updates/nvidia.ko")
                self.assertTrue((root / f"usr/lib/modules/{rel}/kernel/drivers/ntsync.ko").is_file())
                self.assertFalse((root / f"usr/lib/modules/{rel}/kernel/drivers/nova_core.ko").exists())
                self.assertFalse((root / f"usr/lib/modules/{rel}/kernel/drivers/nova_drm.ko").exists())

        def test_trace_icd_rejects_mixed_modes(self):
            for driver, kwargs in (("nouveau", {}), ("nova", {}), ("nvidia", {"vram": True}),
                                   ("nova-kms", {"cyberpunk": True})):
                with self.subTest(driver=driver, kwargs=kwargs), self.assertRaisesRegex(ValueError, "ICD"):
                    build(Path("."), driver, icd=True, **kwargs)

        def test_mixed_stages_both_nvk_and_nvidia_userspace(self):
            with tempfile.TemporaryDirectory() as tmp, patch("__main__.copy") as install, \
                    patch("nvidia.vulkaninfo", return_value=Path("/tool/vulkaninfo")), \
                    patch("graphics.install") as draw, patch("video.install") as vid, \
                    patch("__main__.compile_compute") as spv, \
                    patch("__main__.vulkan", side_effect=[nvidia_icd(), NOVA / "mesa-nvk/libvulkan_nova.so"]) as vk, \
                    patch.object(subprocess, "check_output", return_value=""), \
                    patch.object(subprocess, "run") as compiler:
                root = Path(tmp)
                programs(root, "nova-kms", mixed=True)
                self.assertEqual([c.args[1] for c in vk.call_args_list], ["nvidia", "nova-kms"])
                draw.assert_called_once_with(root)
                vid.assert_called_once_with(root)
                spv.assert_called_once_with(root / "a2000/check-nvk.spv")
                self.assertIn(HERE / "check-vram.rs", compiler.call_args.args[0])
                files = {call.args[1].name for call in install.call_args_list}
                self.assertTrue({"sway", "vkcube", "vulkaninfo", "libGLX_nvidia.so.0",
                                 "libvulkan_nova.so", "libcuda.so.1", "check-nvk.py", "check-render.py"} <= files)
                for driver in ("nouveau", "nvidia", "nova"):
                    with self.assertRaisesRegex(ValueError, "Mixed"):
                        build(root, driver, mixed=True)
                for other in ("cyberpunk", "vram", "icd", "vendor_game", "cuda"):
                    with self.assertRaisesRegex(ValueError, "Mixed"):
                        build(root, "nova-kms", mixed=True, **{other: True})

    unittest.main()
