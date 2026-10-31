"""Execute the consumed real-server startup fixture with a Node-compatible runtime."""
from pathlib import Path
import shutil
import subprocess

root=Path(__file__).resolve().parents[1]
runtime=shutil.which('node') or shutil.which('bun')
if runtime is None:
    raise SystemExit('native worker capability regression requires Node or Bun')
subprocess.run([runtime,'test' if Path(runtime).name.startswith('bun') else '--test',
                str(root/'apps/derp/tests/worker-capability.test.mjs')],check=True)
