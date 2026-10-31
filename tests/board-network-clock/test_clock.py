#!/usr/bin/env python3
"""Run the same board clock controls under each selected workload policy."""
from pathlib import Path
import subprocess
root=Path(__file__).resolve().parents[2]
output=root/'target/board-network-clock-controls';output.mkdir(parents=True,exist_ok=True)
for name,features in [('legacy',[]),('browser',['test-browser']),('local-desktop',['test-browser','test-browser-local-desktop'])]:
    command=['rustc','--edition=2024','--test','-C','opt-level=2']
    for feature in features:command+=['--cfg',f'feature="{feature}"']
    binary=output/name
    subprocess.run(command+[str(Path(__file__).with_name('clock.rs')),'-o',str(binary)],check=True)
    subprocess.run([str(binary)],check=True)
