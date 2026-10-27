#!/usr/bin/env python3
"""Read linked profile evidence on Spark3; no compilation or benchmark."""
import subprocess
from pathlib import Path
cases=[('largest-mapping','run.HLOSvoYV','run-1793126506546996156-884188','mapping-benchmark'),('ordinary-display','run.lBaPQRcH','run-1793126634387876505-909213','display'),('speedometer','run.VEuzaij5','run-1793126636137969365-909965','browser-speedometer')]
for label,run,inv,case in cases:
    elf=Path('/home/crab/Projects/AluminOS-runs')/run/'target/xtask/logs'/inv/'build/aarch64'/case/'cargo/aarch64-unknown-none/release/aluminos-kernel'
    print('PROFILE',label,elf)
    names=subprocess.check_output(['llvm-nm','--demangle',str(elf)],text=True)
    for line in names.splitlines():
        if line.endswith(' T kernel_main') or 'frame_owner::owned::FrameOwner>::acquire' in line:
            address=int(line.split()[0],16);print(line)
            print(subprocess.check_output(['llvm-objdump','-d',f'--start-address={address}',f'--stop-address={address+84}',str(elf)],text=True))
