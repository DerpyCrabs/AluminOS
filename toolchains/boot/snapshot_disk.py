#!/usr/bin/env python3
"""Read-only NBD server presenting an existing ext4 volume + staged ESP as a GPT disk.

Used exclusively for interactive QEMU debugging with `snapshot=on` so QEMU writes
only to its temporary overlay while reading a large physical ext4 partition (such as
Steam game libraries) with zero disk copies and zero writes to the backing volume.
"""
import argparse
import hashlib
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import uuid
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import image as boot_image

SECTOR = 512
NBD_MAGIC = b"NBDMAGIC"
NBD_IHAVEOPT = b"IHAVEOPT"
NBD_OPT_REPLY_MAGIC = 0x3E889045565A9
NBD_REQUEST_MAGIC = 0x25609513
NBD_SIMPLE_REPLY_MAGIC = 0x67446698

NBD_FLAG_FIXED_NEWSTYLE = 1 << 0
NBD_FLAG_NO_ZEROES = 1 << 1
NBD_FLAG_HAS_FLAGS = 1 << 0
NBD_FLAG_READ_ONLY = 1 << 1

NBD_OPT_EXPORT_NAME = 1
NBD_OPT_ABORT = 2
NBD_OPT_INFO = 6
NBD_OPT_GO = 7

NBD_REP_ACK = 1
NBD_REP_INFO = 3
NBD_REP_ERR_UNSUP = (1 << 31) | 1
NBD_INFO_EXPORT = 0
NBD_INFO_BLOCK_SIZE = 3

NBD_CMD_READ = 0
NBD_CMD_WRITE = 1
NBD_CMD_DISC = 2
NBD_CMD_FLUSH = 3

NBD_OK = 0
NBD_EPERM = 1
NBD_EINVAL = 22


def check_unmounted(device: Path) -> None:
    resolved = os.path.realpath(device)
    for line in Path("/proc/mounts").read_text().splitlines():
        parts = line.split()
        if parts and os.path.realpath(parts[0]) == resolved:
            raise ValueError(f"refusing to expose mounted volume: {device}")


def prepare_esp_and_layout(fat: Path, root_size: int, identity: str, esp_out: Path, arch: str):
    boot_image.check_tools()
    files = boot_image.boot_files(fat, arch)
    for name, value in sorted(files.items()):
        identity += name + ":" + hashlib.sha256(value).hexdigest() + "\n"
    esp_size = boot_image.round_up(
        max(64 * 1024 * 1024, sum(map(len, files.values())) * 2 + 8 * 1024 * 1024),
        1024 * 1024,
    )
    regions, layout = boot_image.tables(esp_size // SECTOR, root_size // SECTOR, identity)
    files["root-volume"] = b"ALUMROOT" + uuid.UUID(layout["root"]["guid"]).bytes_le
    files["limine.conf"] += (
        b"\n    module_path: boot():/EFI/AluminOS/root-volume"
        b"\n    module_string: aluminos-root-volume-v1\n"
    )
    with esp_out.open("wb") as stream:
        stream.truncate(esp_size)
    subprocess.run(["mkfs.fat", "--invariant", "-F", "32", "-n", "ALUMINOS", str(esp_out)], stdout=subprocess.DEVNULL, check=True)
    env = dict(os.environ, TZ="UTC", MTOOLS_SKIP_CHECK="0")
    with tempfile.TemporaryDirectory(prefix=".snap-esp-", dir=esp_out.parent) as tmp:
        staged = Path(tmp)
        subprocess.run(["mmd", "-i", str(esp_out), "::/EFI", "::/EFI/AluminOS", "::/EFI/BOOT"], env=env, stdout=subprocess.DEVNULL, check=True)
        for name, value in files.items():
            src = staged / name
            src.write_bytes(value)
            os.utime(src, (315532800, 315532800))
            subprocess.run(["mcopy", "-i", str(esp_out), "-m", str(src), "::/EFI/AluminOS/" + name], env=env, stdout=subprocess.DEVNULL, check=True)
        for name in (arch, "limine.conf"):
            subprocess.run(["mcopy", "-i", str(esp_out), "-m", str(staged / name), "::/EFI/BOOT/" + name], env=env, stdout=subprocess.DEVNULL, check=True)
    subprocess.run(["fsck.fat", "-n", str(esp_out)], stdout=subprocess.DEVNULL, check=True)
    return regions, layout


class CompositeDisk:
    def __init__(self, regions, layout, esp_fd: int, root_fd: int):
        self.total_bytes = layout["sectors"] * SECTOR
        self.esp_start = layout["esp"]["start"] * SECTOR
        self.esp_end = self.esp_start + layout["esp"]["sectors"] * SECTOR
        self.root_start = layout["root"]["start"] * SECTOR
        self.root_end = self.root_start + layout["root"]["sectors"] * SECTOR
        self.esp_fd = esp_fd
        self.root_fd = root_fd
        self.overlays = [(lba * SECTOR, content) for lba, content in regions]

    def read(self, offset: int, length: int) -> bytes:
        if offset < 0 or length < 0 or offset + length > self.total_bytes:
            raise ValueError("out of bounds read")
        end = offset + length
        # Fast path: entire read inside ext4 root partition.
        if offset >= self.root_start and end <= self.root_end:
            return pread_full(self.root_fd, length, offset - self.root_start)
        # Fast path: entire read inside ESP.
        if offset >= self.esp_start and end <= self.esp_end:
            return pread_full(self.esp_fd, length, offset - self.esp_start)
        buf = bytearray(length)
        # Fill ESP overlap.
        s = max(offset, self.esp_start)
        e = min(end, self.esp_end)
        if s < e:
            buf[s - offset : e - offset] = pread_full(self.esp_fd, e - s, s - self.esp_start)
        # Fill root overlap.
        s = max(offset, self.root_start)
        e = min(end, self.root_end)
        if s < e:
            buf[s - offset : e - offset] = pread_full(self.root_fd, e - s, s - self.root_start)
        # Overlay MBR/GPT headers.
        for ov_start, data in self.overlays:
            ov_end = ov_start + len(data)
            s = max(offset, ov_start)
            e = min(end, ov_end)
            if s < e:
                buf[s - offset : e - offset] = data[s - ov_start : e - ov_start]
        return bytes(buf)


def pread_full(fd: int, length: int, offset: int) -> bytes:
    chunks = []
    remaining = length
    pos = offset
    while remaining > 0:
        data = os.pread(fd, remaining, pos)
        if not data:
            raise OSError("unexpected EOF on backing volume")
        chunks.append(data)
        pos += len(data)
        remaining -= len(data)
    return chunks[0] if len(chunks) == 1 else b"".join(chunks)


def recv_exact(conn: socket.socket, n: int) -> bytes:
    buf = bytearray()
    while len(buf) < n:
        chunk = conn.recv(n - len(buf))
        if not chunk:
            raise EOFError("client closed NBD connection")
        buf.extend(chunk)
    return bytes(buf)


def send_opt_reply(conn: socket.socket, opt: int, reply_type: int, payload: bytes = b"") -> None:
    conn.sendall(struct.pack("!QIII", NBD_OPT_REPLY_MAGIC, opt, reply_type, len(payload)) + payload)


def serve_connection(conn: socket.socket, disk: CompositeDisk) -> None:
    tflags = NBD_FLAG_HAS_FLAGS | NBD_FLAG_READ_ONLY
    conn.sendall(NBD_MAGIC + NBD_IHAVEOPT + struct.pack("!H", NBD_FLAG_FIXED_NEWSTYLE | NBD_FLAG_NO_ZEROES))
    cflags = struct.unpack("!I", recv_exact(conn, 4))[0]
    no_zeroes = bool(cflags & NBD_FLAG_NO_ZEROES)
    while True:
        magic, opt, length = struct.unpack("!8sII", recv_exact(conn, 16))
        if magic != NBD_IHAVEOPT:
            return
        _data = recv_exact(conn, length) if length else b""
        if opt == NBD_OPT_EXPORT_NAME:
            conn.sendall(struct.pack("!QH", disk.total_bytes, tflags))
            if not no_zeroes:
                conn.sendall(b"\x00" * 124)
            break
        elif opt in (NBD_OPT_INFO, NBD_OPT_GO):
            send_opt_reply(conn, opt, NBD_REP_INFO, struct.pack("!HQH", NBD_INFO_EXPORT, disk.total_bytes, tflags))
            send_opt_reply(conn, opt, NBD_REP_INFO, struct.pack("!HIII", NBD_INFO_BLOCK_SIZE, 512, 4096, 32 * 1024 * 1024))
            send_opt_reply(conn, opt, NBD_REP_ACK)
            if opt == NBD_OPT_GO:
                break
        elif opt == NBD_OPT_ABORT:
            send_opt_reply(conn, opt, NBD_REP_ACK)
            return
        else:
            send_opt_reply(conn, opt, NBD_REP_ERR_UNSUP)

    while True:
        try:
            hdr = recv_exact(conn, 28)
        except EOFError:
            return
        magic, _flags, cmd, handle, offset, length = struct.unpack("!IHHQQI", hdr)
        if magic != NBD_REQUEST_MAGIC:
            return
        if cmd == NBD_CMD_DISC:
            return
        elif cmd == NBD_CMD_READ:
            try:
                data = disk.read(offset, length)
                conn.sendall(struct.pack("!IIQ", NBD_SIMPLE_REPLY_MAGIC, NBD_OK, handle) + data)
            except Exception:
                conn.sendall(struct.pack("!IIQ", NBD_SIMPLE_REPLY_MAGIC, NBD_EINVAL, handle))
        elif cmd == NBD_CMD_FLUSH:
            conn.sendall(struct.pack("!IIQ", NBD_SIMPLE_REPLY_MAGIC, NBD_OK, handle))
        elif cmd == NBD_CMD_WRITE:
            if length:
                recv_exact(conn, length)
            conn.sendall(struct.pack("!IIQ", NBD_SIMPLE_REPLY_MAGIC, NBD_EPERM, handle))
        else:
            conn.sendall(struct.pack("!IIQ", NBD_SIMPLE_REPLY_MAGIC, NBD_EINVAL, handle))


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--fat", type=Path, required=True)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--socket", type=Path, required=True)
    parser.add_argument("--esp-image", type=Path, required=True)
    parser.add_argument("--arch", default="BOOTX64.EFI")
    parser.add_argument("--chown-uid", type=int, default=-1)
    parser.add_argument("--chown-gid", type=int, default=-1)
    args = parser.parse_args()

    check_unmounted(args.root)
    root_fd = os.open(args.root, os.O_RDONLY)
    try:
        root_size = os.lseek(root_fd, 0, os.SEEK_END)
        if root_size % SECTOR or root_size < 4096:
            raise ValueError("unaligned or short root volume")
        if os.pread(root_fd, 2, 1080) != b"\x53\xef":
            raise ValueError(f"root volume is not ext4: {args.root}")
        sb_uuid = os.pread(root_fd, 16, 1024 + 0x68).hex()
        identity = f"snapshot:{args.root}:{root_size}:{sb_uuid}\n"
        regions, layout = prepare_esp_and_layout(args.fat, root_size, identity, args.esp_image, args.arch)
        esp_fd = os.open(args.esp_image, os.O_RDONLY)
        try:
            disk = CompositeDisk(regions, layout, esp_fd, root_fd)
            if args.socket.exists():
                args.socket.unlink()
            srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            srv.bind(str(args.socket))
            os.chmod(args.socket, 0o600)
            if args.chown_uid >= 0 and args.chown_gid >= 0:
                os.chown(args.socket, args.chown_uid, args.chown_gid)
                os.chown(args.esp_image, args.chown_uid, args.chown_gid)
            srv.listen(4)
            print("READY", flush=True)
            while True:
                conn, _ = srv.accept()
                try:
                    serve_connection(conn, disk)
                except Exception:
                    pass
                finally:
                    conn.close()
        finally:
            os.close(esp_fd)
    finally:
        os.close(root_fd)


if __name__ == "__main__":
    main()
