"""Package the AluminOS H.264 fixture and Vulkan Video probe for nova-kms."""
from pathlib import Path
import shutil
import subprocess


HERE = Path(__file__).resolve().parent


def install(root: Path):
    dest = root / "a2000"
    dest.mkdir(parents=True, exist_ok=True)
    # The fixture and CPU pixel oracle are compiled into the test. The guest
    # already contains libc, libvulkan.so.1 and timeout for the other probes.
    subprocess.run(["cc", "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror",
                    "-isystem", HERE.parents[1] / "toolchains/mesa",
                    HERE / "check-video.c", "-lvulkan", "-o", dest / "check-video"], check=True)
    shutil.copyfile(HERE / "check-video.sh", dest / "check-video.sh")
    (dest / "check-video.sh").chmod(0o755)
