#!/bin/sh
# Invoke on Spark2 only, with a fresh absolute output path.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
output=${1:?Pass a fresh isolated Spark2 output directory}
python3 "$here/rebuild-sections.py" --output "$output" \
  --members \
  options_posix_generic_unistd.cpp.o \
  options_posix_generic_sys-stat.cpp.o \
  options_posix_generic_pthread.cpp.o \
  options_internal_generic_threads.cpp.o \
  options_posix_generic_fcntl.cpp.o \
  options_ansi_generic_stdio.cpp.o \
  options_ansi_generic_time.cpp.o \
  options_posix_generic_posix_stdio.cpp.o \
  options_ansi_generic_file-io.cpp.o \
  options_ansi_generic_stdlib.cpp.o \
  options_posix_generic_termios.cpp.o \
  options_posix_generic_posix-file-io.cpp.o \
  --ak-members Format.cpp.o Time.cpp.o Random.cpp.o \
  --icu-members putil.ao
python3 "$here/audit-sections.py" "$output" > "$output/audit-selected.txt"
