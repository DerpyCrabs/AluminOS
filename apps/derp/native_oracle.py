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
