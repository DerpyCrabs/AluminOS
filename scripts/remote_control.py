"""Query AluminOS or request orderly shutdown over its debug LAN."""
import argparse
import hmac
import math
import socket
import sys
import time
from pathlib import Path

COMMANDS = {"status": 1, "log": 2, "reboot": 3, "shutdown": 4, "follow": 5, "keepalive": 6, "devices": 7, "force-reset": 8, "launch": 9, "renew-boot": 11, "journal": 12, "power": 13, "pointer": 14, "presents": 15, "sample-display": 16, "microphone-level": 17, "camera-frame": 18, "input-latency": 19, "camera-stream": 20, "trace-waits": 21, "video-events": 22, "power-profile": 23, "screenshot": 24, "keypress": 25, "stop-win64": 26, "control-only": 28}
POWER_PROFILES = {"power-saver": 0, "balanced": 1, "performance": 2}


APPLICATIONS = {"derpbird": 1, "ladybird": 1, "derp": 2, "vkquake": 3, "camera": 4, "win64": 5, "linux-vm": 6, "ext4-stress": 7, "linux": 8}


# USB HID keyboard page, unshifted US labels.
KEYS = {label: usage for usage, label in enumerate("abcdefghijklmnopqrstuvwxyz1234567890", 4)}
KEYS.update({"enter": 40, "esc": 41, "backspace": 42, "tab": 43, "space": 44,
             "insert": 73, "home": 74, "pageup": 75, "delete": 76, "end": 77,
             "pagedown": 78, "right": 79, "left": 80, "down": 81, "up": 82})
KEYS.update({f"f{i}": 57 + i for i in range(1, 13)})
KEYS.update({label: i for i, label in enumerate(r"""-=[]\#;'`,./""", 45)})
MODIFIERS = {"ctrl": 1, "shift": 2, "alt": 4, "meta": 8}


def keypress_report(chord):
    *mods, key = chord.lower().split("+")
    if key not in KEYS or any(m not in MODIFIERS for m in mods) or len(mods) != len(set(mods)):
        raise argparse.ArgumentTypeError("expected a US key label or chord, e.g. tab, ctrl+a, shift+tab")
    return bytes([sum(MODIFIERS[m] for m in mods), KEYS[key]])


class ChallengeUnavailable(ConnectionError):
    """The peer closed before it received a command."""


def control(connection, key, command, cursor=0, boot_id=bytes(16), application=None, arguments=(), pointer=None, power_profile=None, keypress=None, region=None):
    with connection.makefile("rb") as stream:
        def read(size):
            data = stream.read(size)
            if len(data) != size:
                raise EOFError("incomplete control response")
            return data

        try:
            challenge = read(32)
        except (OSError, EOFError) as exc:
            raise ChallengeUnavailable("peer did not send the challenge") from exc
        op = bytes([COMMANDS[command]])
        body = op + (cursor.to_bytes(8, "big") + boot_id if command in ("follow", "journal", "video-events") else b"")
        if command == "screenshot" and region is not None:
            op = bytes([27])
            body = op + b"".join(n.to_bytes(2, "big") for n in region)
        if command == "keypress":
            body += keypress
        if command == "pointer":
            x, y, action = pointer
            body += x.to_bytes(2, "big") + y.to_bytes(2, "big") + bytes([action])
        if command == "power-profile":
            body += bytes([POWER_PROFILES[power_profile]])
        if command == "renew-boot":
            body += boot_id
        if command == "launch":
            if arguments:
                browser_url = APPLICATIONS.get(application) == APPLICATIONS["derpbird"] and len(arguments) == 1 and arguments[0].startswith("https://")
                if (application not in ("vkquake", "win64", "linux-vm", "linux") and not browser_url) or len(arguments) > 29 or any("\0" in arg for arg in arguments):
                    raise ValueError("invalid launch arguments")
                argv = b"".join(arg.encode() + b"\0" for arg in arguments)
                if len(argv) > 4096:
                    raise ValueError("launch arguments exceed 4096 bytes")
                op = bytes([10])
                body = op + bytes([APPLICATIONS[application]]) + len(argv).to_bytes(2, "big") + argv
            else:
                body += bytes([APPLICATIONS[application]])
        auth = hmac.digest(key, b"AluminOS control request v1" + challenge + body, "sha256")
        connection.sendall(body + auth)
        header = read(4)
        size = int.from_bytes(header, "big")
        max_size = {"screenshot": 32 * 1024 * 1024, "devices": 1024 * 1024,
                    "status": 64 * 1024}.get(command, 16384)
        if size > max_size:
            raise ValueError("oversized control response")
        payload = read(size)
        tag = hmac.digest(key, b"AluminOS control response v1" + challenge + op + header + payload, "sha256")
        if not hmac.compare_digest(tag, read(32)):
            raise ValueError("invalid response authentication")
        connection.sendall(b"!")
        return payload


def query_peer(peer, key, command, cursor=0, boot_id=bytes(16), timeout=5, application=None, arguments=(), pointer=None, power_profile=None, keypress=None, region=None):
    deadline = time.monotonic() + timeout
    while True:
        try:
            try:
                sock = socket.create_connection(peer, timeout=max(0.01, deadline - time.monotonic()))
            except ConnectionRefusedError as exc:
                raise ChallengeUnavailable(f"control connection refused by {peer[0]}:{peer[1]}") from exc
            except OSError as exc:
                raise ChallengeUnavailable(f"cannot connect to {peer[0]}:{peer[1]}") from exc
            with sock as connection:
                return control(connection, key, command, cursor, boot_id, application, arguments, pointer, power_profile=power_profile, keypress=keypress, region=region)
        except ChallengeUnavailable:
            # No command was sent. A closing TCP forwarding connection can
            # precede the replacement listener during a rapid series of queries.
            if time.monotonic() >= deadline:
                raise
            time.sleep(0.02)


class MonitorPeers:
    """Keep the working path first. All paths use the same device key."""
    def __init__(self, peers, key, timeout=5.0):
        self.peers = list(dict.fromkeys(peers))
        self.key = key
        self.timeout = timeout

    def query(self, command, cursor=0, boot_id=bytes(16), application=None, arguments=(), pointer=None, power_profile=None, keypress=None, region=None):
        for peer in tuple(self.peers):
            try:
                result = query_peer(peer, self.key, command, cursor, boot_id, timeout=self.timeout,
                                    application=application, arguments=arguments, pointer=pointer, power_profile=power_profile, keypress=keypress, region=region)
            except (OSError, EOFError) as error:
                # A lost reply can follow successful execution of a one-shot action.
                if command in ("pointer", "keypress", "control-only", "launch", "reboot", "shutdown", "force-reset") and not isinstance(error, ChallengeUnavailable):
                    raise
                failure = error
                continue
            self.peers.remove(peer)
            self.peers.insert(0, peer)
            return result
        raise failure


def renew_boot(paths, identity, *, follow_reboots=False):
    # A single authenticated transaction checks the boot ID and reloads the
    # watchdog. Journal transfers and link failover may proceed independently.
    result = paths.query("renew-boot", boot_id=identity or bytes(16))
    if len(result) != 17 or result[0] not in (0, 1):
        raise ValueError("malformed watchdog response")
    observed = result[1:]
    if follow_reboots and identity is not None and not result[0] and observed != identity and any(observed):
        # The peer authenticated a different boot. Bind the next renewal to
        # that exact identity, even if the machine restarts again in between.
        return renew_boot(paths, observed)
    if not result[0] or (identity is not None and observed != identity):
        raise SystemExit("supervised boot ended")
    return result[1:]


class BootArchive:
    """File offsets match guest journal offsets, even after collector restart."""

    def __init__(self, directory):
        self.directory = directory
        self.directory.mkdir(parents=True, exist_ok=True)
        self.path = None

    def select(self, identity):
        self.path = self.directory / (identity.hex() + ".log")
        self.path.touch()
        runs = sorted(self.directory.glob("[0-9a-f]" * 32 + ".log"),
                      key=lambda path: path.stat().st_mtime_ns, reverse=True)
        for old in [path for path in runs if path != self.path][2:]:
            old.unlink()
            for suffix in (".gaps", ".fatal"):
                old.with_suffix(suffix).unlink(missing_ok=True)
        return self.path.stat().st_size

    def fatal(self, data):
        path = self.path.with_suffix(".fatal")
        if path.exists() and path.read_bytes() == data:
            return
        pending = path.with_suffix(".fatal.tmp")
        pending.write_bytes(data)
        pending.replace(path)

    def append(self, offset, data):
        with self.path.open("r+b") as stream:
            end = stream.seek(0, 2)
            if offset < end:
                raise ValueError("archive cursor moved backwards")
            if offset > end:
                # Preserve byte offsets in the raw stream and keep explicit
                # half-open loss ranges alongside it for offline diagnosis.
                with self.path.with_suffix(".gaps").open("a") as gaps:
                    gaps.write(f"{end} {offset}\n")
                # An empty reply can be the final observation before reset.
                # Persist its offset even when there is no next chunk.
                if not data:
                    stream.truncate(offset)
            stream.seek(offset)
            stream.write(data)


def decode_journal(payload):
    if len(payload) < 26:
        raise ValueError("incomplete journal header")
    size = int.from_bytes(payload[24:26], "big")
    if size > 1024 or len(payload) < 26 + size:
        raise ValueError("invalid terminal record length")
    return payload[:24] + payload[26 + size:], payload[26:26 + size]


def journal_idle_delay(empty_reads):
    # During active startup the last entries can disappear in a reset. Back
    # off to the normal polling interval after a short burst of empty reads.
    return min(0.2, 0.01 * (1 << min(empty_reads, 5)))


def decode_screenshot(payload):
    """Decode an AluminOS AS88/AS56 screenshot payload into (w, h, orig_w, orig_h, rgb_bytes)."""
    import struct
    if payload == b"invalid screenshot region":
        raise ValueError("screenshot rectangle outside the output")
    if len(payload) < 20 or payload[:4] not in (b"AS88", b"AS56"):
        raise ValueError("invalid screenshot header")
    magic = payload[:4]
    out_w, out_h, orig_w, orig_h = struct.unpack(">4I", payload[4:20])
    rgb = bytearray()
    pos = 20
    end = len(payload)
    if magic == b"AS88":
        while pos < end:
            ctrl = payload[pos]
            pos += 1
            if ctrl & 0x80:
                count = (ctrl & 0x7f) + 2
                rgb.extend(payload[pos:pos + 3] * count)
                pos += 3
            else:
                count = (ctrl & 0x7f) + 1
                nbytes = count * 3
                rgb.extend(payload[pos:pos + nbytes])
                pos += nbytes
    else:
        while pos < end:
            ctrl = payload[pos]
            pos += 1
            if ctrl & 0x80:
                count = (ctrl & 0x7f) + 2
                px = payload[pos] | (payload[pos + 1] << 8)
                pos += 2
                r = ((px >> 11) & 0x1f) * 255 // 31
                g = ((px >> 5) & 0x3f) * 255 // 63
                b = (px & 0x1f) * 255 // 31
                rgb.extend(bytes((r, g, b)) * count)
            else:
                count = (ctrl & 0x7f) + 1
                for _ in range(count):
                    px = payload[pos] | (payload[pos + 1] << 8)
                    pos += 2
                    r = ((px >> 11) & 0x1f) * 255 // 31
                    g = ((px >> 5) & 0x3f) * 255 // 63
                    b = (px & 0x1f) * 255 // 31
                    rgb.append(r)
                    rgb.append(g)
                    rgb.append(b)
    if len(rgb) != out_w * out_h * 3:
        raise ValueError(f"screenshot pixel count mismatch: got {len(rgb)} for {out_w}x{out_h}")
    return out_w, out_h, orig_w, orig_h, bytes(rgb)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("peer", help="guest IPv4:journal-port")
    parser.add_argument("command", choices=[name for name in COMMANDS if name not in ("renew-boot", "journal")] + ["supervise"],
                        help="supervise renews the trial watchdog; force-reset immediately resets hardware and can lose unflushed writes")
    parser.add_argument("--key", type=Path, required=True)
    parser.add_argument("--chord", type=keypress_report, help="US key label with optional ctrl+shift+alt+meta modifiers")
    parser.add_argument("--position", type=int, nargs=2, metavar=("X","Y"), help="normalized pointer coordinates, 0..65535")
    parser.add_argument("--button", choices=("move","press","release"), default="move")
    parser.add_argument("--archive", type=Path, help="keep the three most recent boot logs in this directory")
    parser.add_argument("--alternate", action="append", default=[], metavar="HOST:PORT",
                        help="additional control path to the same guest")
    parser.add_argument("--timeout", type=float, default=5.0, help="control timeout per path in seconds")
    parser.add_argument("--profile", choices=tuple(POWER_PROFILES), help="power profile for power-profile command")
    parser.add_argument("--region", type=int, nargs=4, metavar=("X", "Y", "WIDTH", "HEIGHT"),
                        help="capture a screenshot region at native pixel resolution (up to 4 Mi pixels)")
    parser.add_argument("--out", type=Path, help="output PNG path for screenshot command")
    parser.add_argument("application", nargs="?", choices=APPLICATIONS)
    tokens = sys.argv[1:]
    split = tokens.index("--") if "--" in tokens else len(tokens)
    args = parser.parse_args(tokens[:split])
    if args.region is not None:
        x, y, width, height = args.region
        if (args.command != "screenshot" or not all(0 <= n <= 65535 for n in args.region)
                or not 1 <= width * height <= 16777216):
            parser.error("--region requires screenshot and a valid pixel rectangle")
    arguments = tokens[split + 1:]
    if arguments and args.command != "launch":
        parser.error("program arguments require launch")
    if (args.command == "launch") != bool(args.application):
        parser.error("launch requires an application name")
    if not math.isfinite(args.timeout) or args.timeout <= 0:
        parser.error("--timeout must be positive and finite")
    if args.archive and args.command != "follow":
        parser.error("--archive requires follow")
    archive = BootArchive(args.archive) if args.archive else None
    key = args.key.read_bytes()
    if len(key) != 32:
        parser.error("expected a 32-byte key")
    endpoints = [item.rsplit(":", 1) for item in [args.peer, *args.alternate]]
    paths = MonitorPeers([(name, int(number)) for name, number in endpoints], key, timeout=args.timeout)
    if (args.command == "keypress") != (args.chord is not None):
        parser.error("--chord is required for keypress only")
    if args.command == "keypress":
        response = paths.query("keypress", keypress=args.chord)
        sys.stdout.buffer.write(response)
        sys.exit(0 if response == b"queued\n" else 1)
    if args.command == "pointer":
        if args.position is None or any(not 0 <= n <= 65535 for n in args.position):
            parser.error("pointer requires --position X Y in 0..65535")
        action = ("move","press","release").index(args.button)
        response = paths.query("pointer", pointer=(*args.position, action))
        sys.stdout.buffer.write(response)
        sys.exit(0 if response == b"queued\n" else 1)
    if args.command == "control-only":
        response = paths.query("control-only")
        sys.stdout.buffer.write(response)
        sys.exit(0 if response == b"control-only\n" else 1)
    if args.command == "power-profile":
        if not args.profile:
            parser.error("power-profile requires --profile power-saver|balanced|performance")
        response = paths.query("power-profile", power_profile=args.profile)
        sys.stdout.buffer.write(response)
        sys.exit(0 if response.startswith(b"power_profile=") else 1)
    if args.command == "screenshot":
        import struct
        import zlib
        paths.timeout = max(paths.timeout, 20.0)
        payload = paths.query("screenshot", region=args.region)
        out_w, out_h, orig_w, orig_h, rgb = decode_screenshot(payload)
        raw = bytearray()
        stride = out_w * 3
        for y in range(out_h):
            raw.append(0)
            raw.extend(rgb[y * stride:(y + 1) * stride])
        def chunk(tag, data):
            return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xffffffff)
        png = (
            b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">2I5B", out_w, out_h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(bytes(raw), 6))
            + chunk(b"IEND", b"")
        )
        out_path = args.out or Path("target/screenshot.png")
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_bytes(png)
        print(f"saved {out_path} ({out_w}x{out_h} from {orig_w}x{orig_h}, wire={len(payload)}B, png={len(png)}B)")
        sys.exit(0)
    if args.command == "launch":
        response = paths.query("launch", application=args.application, arguments=arguments)
        sys.stdout.buffer.write(response)
        sys.exit(0 if response == b"queued\n" else 1)
    if args.command == "video-events":
        import json
        import struct
        sys.path.insert(0,str(Path(__file__).resolve().parents[1] / "tests/desktop-ux"))
        from trace_reader import KINDS
        cursor, identity = 0, bytes(16)
        while True:
            try:
                payload = paths.query("video-events", cursor, identity)
            except (OSError, EOFError) as error:
                print(f"video trace connection lost: {error}", file=sys.stderr, flush=True)
                time.sleep(.25)
                continue
            if len(payload) < 32 or (len(payload) - 32) % 48:
                raise ValueError("invalid video trace page")
            oldest, next_cursor = struct.unpack_from("<QQ", payload, 16)
            if identity != bytes(16) and (payload[:16] != identity or cursor < oldest or next_cursor < cursor):
                raise ValueError("video trace discontinuity")
            identity = payload[:16]
            for seq, ns, kind, view, operation, detail in struct.iter_unpack("<6Q", payload[32:]):
                print(json.dumps(dict(sequence=seq, guest_ns=ns, kind=KINDS[kind],
                                      view=view, operation=operation, detail=detail)))
            sys.stdout.flush()
            # Drain a full page immediately. Otherwise let events accumulate
            # between authenticated TCP connections, as the VM sampler does.
            if len(payload) < 32 + 300 * 48:
                time.sleep(.25)
            cursor = next_cursor
    if args.command == "supervise":
        initial = None
        while True:
            try:
                initial = renew_boot(paths, initial, follow_reboots=True)
                print(f"watchdog renewed boot={initial.hex()}", flush=True)
                time.sleep(10)
            except (OSError, EOFError) as error:
                if initial is not None:
                    print(f"watchdog renewal unconfirmed: {error}", file=sys.stderr, flush=True)
                time.sleep(1)
    cursor = 0
    boot_id = bytes(16)
    disconnected = False
    last_fatal = None
    empty_reads = 0
    while True:
        try:
            fault = b""
            if args.command == "follow":
                try:
                    result, fault = decode_journal(paths.query("journal", cursor, boot_id))
                except EOFError:
                    # Older kernels close an authenticated unknown command.
                    result = paths.query("follow", cursor, boot_id)
            else:
                result = paths.query(args.command, cursor, boot_id)
        except (OSError, EOFError) as exc:
            if args.command != "follow":
                raise
            if not disconnected:
                print(f"journal connection lost: {exc}; reconnecting", file=sys.stderr)
            disconnected = True
            time.sleep(0.5)
            continue
        disconnected = False
        if args.command != "follow":
            sys.stdout.buffer.write(result)
            break
        if len(result) < 24:
            raise ValueError("missing journal offset")
        first = int.from_bytes(result[:8], "big")
        if result[8:24] != boot_id:
            if boot_id != bytes(16):
                print("new AluminOS boot", file=sys.stderr)
            boot_id = result[8:24]
            cursor = archive.select(boot_id) if archive else 0
        if fault and last_fatal != (boot_id, fault):
            if archive:
                archive.fatal(fault)
            print(f"terminal failure [{boot_id.hex()}]: {fault.decode(errors='replace')}", file=sys.stderr, flush=True)
            last_fatal = boot_id, fault
        if cursor > first:
            continue
        if first != cursor:
            print(f"journal discontinuity: expected {cursor}, received {first}", file=sys.stderr)
        if archive:
            if first != cursor or len(result) > 24:
                archive.append(first, result[24:])
        else:
            sys.stdout.buffer.write(result[24:])
            sys.stdout.buffer.flush()
        cursor = first + len(result) - 24
        if len(result) == 24:
            time.sleep(journal_idle_delay(empty_reads))
            empty_reads += 1
        else:
            empty_reads = 0
