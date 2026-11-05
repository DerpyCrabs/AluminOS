"""Finite navigation evidence; saved history is distinct from a fresh reload."""
import re


def current(serial, view):
    records = re.findall(r'Shell browser document view=(\d+) id=(\d+:\d+) complete=(true|false) url=([^\r\n]+)', serial)
    values = [(tuple(map(int,doc.split(":"))), complete == 'true', url) for identity, doc, complete, url in records if int(identity) == view]
    return values[-1] if values else None


def ready(serial, view, url, departed=None):
    record = current(serial, view)
    if not record:
        return None
    identity, complete, actual = record
    return identity if all(part > 0 for part in identity) and identity != departed and complete and actual == url else None


def marker(log, nonce, saved, view, identity, url):
    known = saved.get((view, identity))
    if known:
        return known[1] if known[0] == url else None
    if url == 'https://aluminos.test/shell-input':
        return (180, 0, 0)
    page = url.rsplit('/', 1)[-1]
    if page not in ('a', 'b'):
        return None
    records = re.findall(r'NAVIGATION RESPONSE page=([ab]) visit=(\d+) color=(\d+),(\d+),(\d+) nonce=([0-9a-f]{32})', log)
    candidates = [(int(visit), tuple(map(int, (r, g, b)))) for p, visit, r, g, b, actual_nonce in records
                  if p == page and actual_nonce == nonce and 1 <= int(visit) <= 127 and all(int(c) <= 255 for c in (r, g, b))]
    return candidates[-1][1] if candidates else None


def retired(serial, view):
    position = 0
    for marker in (f'Shell retirement collected view={view}', f'Shell retirement barrier view={view}', f'shell-closed view={view} proof=1'):
        match = re.search(re.escape(marker)+r'(?=\r?\n|$)', serial[position:])
        if match is None:
            return False
        position += match.end()
    return True
