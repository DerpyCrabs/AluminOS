#!/usr/bin/env python3
from pathlib import Path
import hashlib
here=Path(__file__).resolve().parent
source=here.parents[4]/"toolchains/cxx/libc-working-set/native-smoke.cpp"
assert hashlib.sha256(source.read_bytes()).hexdigest()=="595da2d53ae1dc66557d4b90dd531b4117d988a82e780d9579254661a36352f7"
(here/"native-smoke.cpp").write_bytes(source.read_bytes())
