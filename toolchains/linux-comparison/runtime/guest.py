#!/usr/bin/env python3
"""Local orchestration only: all guest commands execute on Spark3's Linux VM."""
import shlex,subprocess,sys
wrapper='/home/crab/Projects/AluminOS-linux-comparison/recipe/ssh.sh'
raise SystemExit(subprocess.run(['ssh','spark-3',shlex.join([wrapper,shlex.join(sys.argv[1:])])]).returncode)
