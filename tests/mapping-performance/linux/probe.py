"""Run inside Linux guest; read-only configuration, one private 16MiB probe."""
import mmap, ctypes, pathlib
m = mmap.mmap(-1, 16777216, flags=mmap.MAP_PRIVATE | mmap.MAP_ANONYMOUS,
              prot=mmap.PROT_READ | mmap.PROT_WRITE)
addr = ctypes.addressof(ctypes.c_char.from_buffer(m))
m[::4096] = bytes(4096)
lines = pathlib.Path('/proc/self/smaps').read_text().splitlines()
start = next(i for i, line in enumerate(lines)
             if '-' in line.split()[0] and
             int(line.split()[0].split('-')[0], 16) <= addr <
             int(line.split()[0].split('-')[1], 16))
end = next((i for i in range(start + 1, len(lines))
            if '-' in lines[i].split()[0]), len(lines))
print('target_start', hex(addr))
print('\n'.join(lines[start:end]))
print(pathlib.Path('/proc/pressure/memory').read_text())
