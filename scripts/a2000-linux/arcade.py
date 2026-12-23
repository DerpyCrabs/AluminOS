"""Package Tide Runner with its two embedded shaders for the Nova guest."""
from pathlib import Path
import re
import subprocess
import tempfile


def install(root: Path):
    source = Path(__file__).with_name("arcade.c")
    dest = root / "a2000"
    dest.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        for stage, name, shader in re.findall(
            r"/\* GLSL (vert|frag) (\w+)\n(.*?)\*/", source.read_text(), re.DOTALL
        ):
            subprocess.run(["glslangValidator", "--stdin", "-V", "-S", stage,
                            "--vn", name, "-o", Path(tmp) / f"{name}.h"],
                           text=True, input=shader, check=True)
        subprocess.run(["cc", "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror",
                        "-I", tmp, source, "-lSDL3", "-lvulkan", "-lm", "-o", dest / "arcade"],
                       check=True)
