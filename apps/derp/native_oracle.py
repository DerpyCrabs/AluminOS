"""Native app launch evidence; pixels and guest interaction are checked separately."""
import re

def ready_for_view(serial, view):
    return re.search(rf'\bderp-native ready view={view}(?=\s|$)', serial) is not None

def module_assets(requests):
    return tuple(sorted(set(re.findall(r'DERP GET (/assets/\S+) status=200(?:\s|$)', requests))))

def launch_prerequisites(serial, requests, view):
    return (view >= 3 and ready_for_view(serial, view)
            and len(module_assets(requests)) >= 10
            and 'https start error=Capacity' not in serial)

def reopen_identity(serial, closed_view):
    """Require completed close, the same app identity and a fresh monotonic view.

    This establishes identity only; callers still require ready/HTTP/pixels.
    """
    initial = re.search(rf'\bderp-native launch view={closed_view} status=0 producer=1 app=(\d+) reopen=false(?=\s|$)', serial)
    if not initial:
        return None
    closed = re.search(rf'\bderp-native closed view={closed_view} result=Ok\(\(\)\)(?=\s|$)', serial[initial.end():])
    if not closed:
        return None
    after_close = serial[initial.end() + closed.end():]
    for launch in re.finditer(r'\bderp-native launch view=(\d+) status=0 producer=1 app=(\d+) reopen=true(?=\s|$)', after_close):
        view, app = map(int, launch.groups())
        if app == int(initial[1]) and view > closed_view:
            return app, view
    return None
