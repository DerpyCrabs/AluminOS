#!/usr/bin/env python3
"""Verify sequential application launches on a bare-metal Khadas Mind."""
import argparse
import json
import math
import re
import shlex
import struct
import subprocess
import sys
import time
import zlib
from dataclasses import dataclass
from pathlib import Path

if __package__:
    from . import remote_control
else:
    import remote_control

ROOT = Path(__file__).resolve().parents[1]
DEVICE = "/dev/nvme0n1p4"
SSH = ["ssh", "-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=3",
       "-o", "ControlMaster=auto", "-o", "ControlPersist=60",
       "-o", "ControlPath=~/.ssh/aluminos-verify-%C"]
TAIL = (1 << 64) - 1
ERRORS = (OSError, ValueError, RuntimeError, subprocess.SubprocessError)


def seconds(value):
    n = float(value)
    if not math.isfinite(n) or n <= 0:
        raise ValueError("timeout must be positive and finite")
    return n


@dataclass
class Step:
    name: str
    app: str
    args: list
    expect: re.Pattern
    fail: re.Pattern | None
    timeout: float


def parse_step(spec):
    fields = {}
    try:
        # Keep alternation inside regex values. A pipe followed by key= starts a field.
        for item in re.split(r"\|(?=[\w-]+=)", spec):
            key, value = item.split("=", 1)
            if key not in {"name", "app", "args", "expect", "fail", "timeout"} or key in fields or not value:
                raise ValueError(f"invalid or duplicate field {key!r}")
            fields[key] = value
        if fields["app"] not in remote_control.APPLICATIONS:
            raise ValueError("unknown application")
        return Step(fields["name"], fields["app"], shlex.split(fields.get("args", "")),
                    re.compile(fields["expect"].encode(), re.M),
                    re.compile(fields["fail"].encode(), re.M) if "fail" in fields else None,
                    seconds(fields.get("timeout", 30)))
    except (ValueError, KeyError, re.error) as error:
        raise argparse.ArgumentTypeError(f"invalid step: {error}") from error


def deploy_verified(code, output):
    verified = False
    for line in output.splitlines():
        try:
            report = json.loads(line)
        except ValueError:
            continue
        if isinstance(report, dict) and "verified" in report:
            verified = report["verified"] is True
    return verified and code in (0, 1, 255)


def decode_faults(data):
    if len(data) not in (4 * 4096, 8 * 4096):
        raise ValueError(f"unexpected fault ring size {len(data)}")
    records = []
    slots = len(data) // 4096
    for slot in range(slots):
        page = data[slot * 4096:(slot + 1) * 4096]
        sequence, size, crc = struct.unpack_from("<QII", page, 8)
        if page[:8] != b"ALUMFLT2" or not sequence or (sequence - 1) % slots != slot:
            continue
        payload = page[24:24 + size]
        if size and len(payload) == size and zlib.crc32(page[8:16] + payload) == crc:
            records.append(dict(slot=slot, seq=sequence, text=payload.decode(errors="replace")))
    return sorted(records, key=lambda record: record["seq"], reverse=True)


def remaining(deadline):
    left = deadline - time.monotonic()
    if left <= 0:
        raise TimeoutError("deadline expired")
    return left


# Run the same protocol client on either host without installing this runner on Spark.
QUERY = """
import json, sys
from pathlib import Path
namespace = {"__name__": "remote_control"}
exec(sys.stdin.buffer.read(), namespace)
host, port, key_path, command, timeout, cursor, boot, app, args = json.loads(sys.argv[1])
key = Path(key_path).expanduser().read_bytes()
if len(key) != 32:
    sys.exit("expected a 32-byte control key")
response = namespace["query_peer"]((host, port), key, command, cursor, bytes.fromhex(boot),
                                   timeout, app, args)
sys.stdout.buffer.write(response)
"""


class Guest:
    def __init__(self, options):
        self.options = options
        self.host, port = options.target.rsplit(":", 1)
        self.port = int(port)
        if not self.host or not 1 <= self.port <= 65535:
            raise ValueError("target must be HOST:PORT")
        self.source = (ROOT / "scripts/remote_control.py").read_bytes()
        self.boot = bytes(16)

    def query(self, command, deadline, cursor=0, step=None):
        timeout = remaining(deadline)
        request = [self.host, self.port, self.options.key, command, min(timeout, 4), cursor,
                   self.boot.hex(), step.app if step else None, step.args if step else []]
        cmd = ["python3", "-c", QUERY, json.dumps(request)]
        if self.options.supervisor != "none":
            cmd = [*SSH, "--", self.options.supervisor, shlex.join(cmd)]
        result = subprocess.run(cmd, input=self.source, capture_output=True, timeout=timeout)
        if result.returncode:
            raise RuntimeError(result.stderr.decode(errors="replace").strip().split("\n")[-1]
                               or f"{command} exited {result.returncode}")
        return result.stdout

    def journal(self, cursor, deadline):
        page, fatal = remote_control.decode_journal(self.query("journal", deadline, cursor))
        first = int.from_bytes(page[:8], "big")
        identity = page[8:24]
        if any(self.boot) and identity != self.boot:
            raise RuntimeError("guest rebooted during verification")
        self.boot = identity
        if fatal:
            return first, page[24:], fatal.decode(errors="replace")
        return first, page[24:], None


def run_step(guest, step, deadline, observed=None):
    # The kernel clamps an out-of-range cursor to its byte count. A busy console
    # returns the requested cursor unchanged, so retry that case before launch.
    if observed is None:
        observed = bytearray()
    while True:
        first, data, fatal = guest.journal(TAIL, deadline)
        if fatal:
            raise RuntimeError("guest terminal fault: " + fatal)
        if first != TAIL:
            cursor = first + len(data)
            break
        time.sleep(min(.1, remaining(deadline)))
    reply = guest.query("launch", deadline, step=step)
    if reply != b"queued\n":
        raise RuntimeError(f"launch rejected: {reply!r}")
    pending_fatal = None
    next_keepalive = time.monotonic() + 10.0
    while True:
        now = time.monotonic()
        if deadline - now < 1.0:
            raise TimeoutError("step timeout")
        if now >= next_keepalive:
            try:
                guest.query("keepalive", min(deadline, now + 10.0))
                next_keepalive = time.monotonic() + 10.0
            except ERRORS as error:
                print(f"keepalive retry: {error}", file=sys.stderr, flush=True)
                next_keepalive = time.monotonic() + 2.0
        try:
            first, data, fatal = guest.journal(cursor, deadline)
        except ERRORS as error:
            if pending_fatal:
                raise RuntimeError("guest terminal fault: " + pending_fatal) from error
            raise
        if first != cursor:
            raise RuntimeError(f"journal discontinuity at {cursor}, received {first}")
        pending_fatal = fatal or pending_fatal
        if data:
            cursor += len(data)
            observed.extend(data)
            if pending_fatal:
                continue  # Drain the remaining pages even if an earlier line matched.
            if step.fail and (match := step.fail.search(observed)):
                raise RuntimeError(match.group().decode(errors="replace"))
            if step.expect.search(observed):
                return
        elif pending_fatal:
            raise RuntimeError("guest terminal fault: " + pending_fatal)
        else:
            time.sleep(min(.05, remaining(deadline)))


def wait_ready(probe, deadline):
    while True:
        try:
            return probe(min(deadline, time.monotonic() + 5))
        except ERRORS as error:
            left = deadline - time.monotonic()
            if left <= .2:
                raise TimeoutError(f"readiness timeout: {error}") from error
            time.sleep(min(.3, left))


def mind(command, timeout):
    return subprocess.run([*SSH, "mind", shlex.join(["bash", "-c", command])], capture_output=True, timeout=timeout)


def run_ssh(host, command, timeout):
    if host == "mind":
        return mind(command, timeout)
    return subprocess.run([*SSH, host, shlex.join(["bash", "-c", command])], capture_output=True, timeout=timeout)


def linux_checks(guest, options, report):
    started = time.monotonic()
    deadline = started + options.linux_timeout
    ssh_host = getattr(options, "ssh_host", None) or getattr(options, "machine", "mind")
    ext4_device = getattr(options, "ext4", DEVICE)
    quoted_device = shlex.quote(ext4_device)
    try:
        if guest.query("reboot", min(deadline, started + 5)) != b"reboot\n":
            raise RuntimeError("guest rejected reboot")
    except ERRORS as error:
        report["errors"].append(f"reboot: {error}")

    def ssh_ready(end):
        run_ssh(ssh_host, "true", remaining(end)).check_returncode()

    wait_ready(ssh_ready, deadline)
    report["linux_seconds"] = round(time.monotonic() - started, 2)
    try:
        check = run_ssh(ssh_host, f"sudo -n e2fsck -fn {quoted_device}", 300)
        report["fsck"] = {0: "clean", 4: "dirty"}.get(check.returncode, "error")
        if check.returncode:
            report["errors"].append(f"fsck exit {check.returncode}: " +
                                    (check.stdout + check.stderr).decode(errors="replace").strip())
    finally:
        if report["errors"] or any(row["result"] == "FAIL" for row in report["steps"]):
            dump = run_ssh(ssh_host, "dir=$(mktemp -d) || exit 1; file=\"$dir/faults\"; "
                           "trap 'sudo -n rm -f \"$file\"; rmdir \"$dir\"' EXIT; "
                           f'sudo -n debugfs -R "dump /kernel-faults $file" {quoted_device} 2>/dev/null && sudo -n cat "$file"', 20)
            if dump.returncode == 0 and dump.stdout:
                report["faults"] = decode_faults(dump.stdout)
            else:
                report["faults"] = []


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--machine", default="mind",
                        help="Runner/machine name for `remote.sh build` and `deploy-physical`")
    parser.add_argument("--ssh-host", default=None,
                        help="SSH host for post-reboot Linux fsck/fault checks (defaults to --machine)")
    parser.add_argument("--ext4", default=DEVICE,
                        help="Persistent ext4 partition path on the target physical machine")
    parser.add_argument("--bootnext", default="0006",
                        help="UEFI BootNext entry ID for one-shot AluminOS trial boot")
    parser.add_argument("--deploy", action="store_true")
    parser.add_argument("--no-build", action="store_true",
                        help="Skip `remote.sh build --machine <machine>` before `--deploy`")
    parser.add_argument("--supervisor", default="spark-3", help="SSH host, or none for direct TCP")
    parser.add_argument("--target", default="192.168.8.130:48162")
    parser.add_argument("--key", default="~/.local/share/aluminos/journal.key",
                        help="32-byte key path on the supervisor (local in direct mode)")
    parser.add_argument("--boot-timeout", type=seconds, default=60)
    parser.add_argument("--linux-timeout", type=seconds, default=45)
    parser.add_argument("--reboot-linux", action="store_true")
    parser.add_argument("--continue-on-fail", action="store_true")
    parser.add_argument("--save-log", default=None, help="Write full unfiltered step journal to path")
    parser.add_argument("--step", type=parse_step, action="append", default=[],
                        help="name=NAME|app=APP|expect=REGEX[|args=SHELL-WORDS|fail=REGEX|timeout=SECONDS]")
    options = parser.parse_args(argv)
    rows = [dict(name=s.name, result="SKIP", seconds=None) for s in options.step]
    report = dict(boot_seconds=None, status=None, markers=[], steps=rows, linux_seconds=None,
                  fsck="skipped", faults=None, errors=[])
    attempted_boot = False
    try:
        guest = Guest(options)
        if options.deploy:
            if not options.no_build:
                build_cmd = [str(ROOT / "scripts/remote.sh"), "build", "--machine", options.machine]
                built = subprocess.run(build_cmd, cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
                if built.returncode != 0:
                    print(built.stdout.decode(errors="replace"), file=sys.stderr)
                    raise RuntimeError(f"build failed before deploy (exit {built.returncode})")
            cmd = [str(ROOT / "scripts/remote.sh"), "deploy-physical", "--machine", options.machine,
                   "--ext4", options.ext4, "--bootnext", options.bootnext, "--reboot"]
            deployed = subprocess.run(cmd, cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            if not deploy_verified(deployed.returncode, deployed.stdout):
                print(deployed.stdout.decode(errors="replace"), file=sys.stderr)
                raise RuntimeError(f"unverified deployment (exit {deployed.returncode})")
        attempted_boot = True
        started = time.monotonic()
        status = wait_ready(lambda end: guest.query("status", end), started + options.boot_timeout)
        report["boot_seconds"] = round(time.monotonic() - started, 2)
        report["status"] = status.decode(errors="replace").strip()
        deadline = time.monotonic() + options.boot_timeout
        first, initial, fatal = guest.journal(0, deadline)
        report["boot_id"] = guest.boot.hex()
        if fatal:
            raise RuntimeError("guest terminal fault during boot: " + fatal)
        report["journal_start"] = first
        if options.save_log:
            Path(options.save_log).write_bytes(b"")
        snapshot = guest.query("log", deadline)
        report["markers"] = list(dict.fromkeys(line for line in (initial + b"\n" + snapshot).decode(
            errors="replace").splitlines() if any(m in line for m in ("desktop-config", "desktop-presented", "gpu-compositor", "cpu-compose"))))
        print(f"Boot {report['boot_seconds']}s  {report['status']}", *report["markers"], sep="\n", file=sys.stderr)
        for step, row in zip(options.step, rows):
            started = time.monotonic()
            try:
                guest.query("keepalive", started + 4)
            except ERRORS:
                pass
            observed = bytearray()
            try:
                run_step(guest, step, started + step.timeout, observed)
                row["result"] = "PASS"
            except ERRORS as error:
                row.update(result="FAIL", error=str(error))
                if not options.continue_on_fail:
                    break
            finally:
                row["seconds"] = round(time.monotonic() - started, 2)
                if options.save_log:
                    with Path(options.save_log).open("ab") as stream:
                        row["log_offset"] = stream.tell()
                        row["log_bytes"] = len(observed)
                        stream.write(observed)
                if observed:
                    lines = observed.decode(errors="replace").splitlines()
                    noisy = ("video-memory ns=", "gpu-composition stamp=", "gpu-painting backend=", "Intel render sequence=", "owned-mapping")
                    interesting = [l for l in lines if not any(n in l for n in noisy)]
                    tail = (interesting if interesting else lines)[-120:]
                    row["log_tail"] = tail
                    print(f"--- {step.name} ({row['result']}, {row['seconds']}s) ---", *tail, sep="\n", file=sys.stderr)
    except ERRORS as error:
        report["errors"].append(str(error))
    if attempted_boot and report["status"] is not None:
        try:
            final_st = guest.query("status", time.monotonic() + 5).decode(errors="replace").strip()
            report["final_status"] = final_st
            print(f"Final status:\n{final_st}", file=sys.stderr)
            if not final_st:
                raise RuntimeError("empty status")
            _, _, fatal = guest.journal(TAIL, time.monotonic() + 5)
            if fatal:
                raise RuntimeError("guest terminal fault: " + fatal)
        except ERRORS as error:
            report["errors"].append(f"Final verification: {error}")
    if attempted_boot and options.reboot_linux:
        try:
            linux_checks(guest, options, report)
        except ERRORS as error:
            report["errors"].append(f"Linux verification: {error}")
    report["passed"] = not report["errors"] and all(row["result"] == "PASS" for row in rows)
    print("Step                 Result  Seconds", file=sys.stderr)
    for row in rows:
        print(f"{row['name']:20} {row['result']:6}  {row['seconds']}  {row.get('error', '')}", file=sys.stderr)
    print(f"Linux return {report['linux_seconds']}s   fsck {report['fsck']}", file=sys.stderr)
    if report["faults"]:
        latest = report["faults"][0]
        print(f"Newest stored fault #{latest['seq']}  {latest['text']}", file=sys.stderr)
    print(json.dumps(report))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
