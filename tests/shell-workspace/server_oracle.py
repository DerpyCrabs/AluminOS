"""Native feed prerequisites for the physical external-server selector gate.

These receipts alone do not prove Connected. The caller must also qualify the
live native app body and the shell's rendered Connected snapshot after launch.
"""
import re
from pathlib import Path
from urllib.parse import urlsplit


def backend_origin(value):
    """Validate the explicit loopback address; caller records backend ownership."""
    try:
        parsed = urlsplit(value)
        port = parsed.port
    except ValueError as error:
        raise ValueError('owned loopback HTTP origin required') from error
    if (parsed.scheme != 'http' or parsed.hostname != '127.0.0.1'
            or parsed.username is not None or parsed.password is not None
            or parsed.path or parsed.query or parsed.fragment
            or port is None or not 1024 <= port <= 65535 or port in (3001, 8443)):
        raise ValueError('owned loopback HTTP origin required')
    if value != f'http://127.0.0.1:{port}':
        raise ValueError('canonical owned loopback HTTP origin required')
    return value


def fixture_environment(environment, origin=None):
    """Default replay ignores ambient services; an override must be explicit."""
    result = dict(environment)
    result.pop('ALUMINOS_DERP_ORIGIN', None)
    if origin is not None:
        result['ALUMINOS_DERP_ORIGIN'] = backend_origin(origin)
    return result


def fixture_requests(output):
    """Workspace replay owns fixture stdout; copied HTTPS logs are historical."""
    path = Path(output)/'fixture.log'
    return path.read_text(errors='replace') if path.exists() else ''


def connected_feed(serial, requests, view):
    """Tie this newly launched native subscriber to a real external SSE response."""
    if view < 3:
        return False
    launched = re.search(rf'\bderp-native launch view={view} status=0 producer=1 app=\d+ reopen=false(?=\s|$)', serial)
    if not launched:
        return False
    if not re.search(rf'\bderp-native ready view={view}(?=\s|$)', serial):
        return False
    # Subscribe can happen inside initial construction, before launch returns.
    subscriptions = re.findall(rf'\bderp-feed subscribe view={view} channel=(\d+) subscription=(\d+)(?=\s|$)', serial)
    if len(subscriptions) != 1 or any(int(value) == 0 for value in subscriptions[0]):
        return False
    channel, subscription = subscriptions[0]
    started = re.search(rf'\bderp-feed delivery view={view} channel={channel} epoch=([1-9]\d*) kind=0(?=\s|$)', serial)
    # Start carries a producer lease; Data carries this consumer subscription.
    if not started or not re.search(rf'\bderp-feed delivery view={view} channel={channel} epoch={subscription} kind=2(?=\s|$)', serial[started.end():]):
        return False
    if re.search(rf'\bderp-feed delivery view={view} status=\d+ quarantined(?=\s|$)', serial):
        return False
    # The finite shell-input primary has no app feed. This one app adds one
    # real stream; historical or duplicate responses cannot qualify this gate.
    return len(re.findall(r'\bDERP GET /api/events/stream status=200(?=\s|$)', requests)) == 1
