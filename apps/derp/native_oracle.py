"""Native app launch evidence; pixels and guest interaction are checked separately."""
import re
import hashlib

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

# Independently inspected/accepted cold10 text4-025.ppm, SHA256
# 54bdc7733da9899e6f6b4ea6d325b60ccc32ea7880f2fcc118590e223d51d0ce.
# Only the actual document glyphs “Derp ARM acceptance document” are sampled;
# toolbar and Loading-editor states cannot substitute for content readiness.
TEXT_REFERENCE_CAPTURE_SHA256 = '54bdc7733da9899e6f6b4ea6d325b60ccc32ea7880f2fcc118590e223d51d0ce'
TEXT_REGION = (60, 176, 296, 192)
TEXT_REGION_SHA256 = '0e91350f7355ea0890b014fec11c0a982ed40eda5c226bf3d614999718de67c0'

def text_content_rendered(width, height, pixels):
    if (width, height) != (1024, 768) or len(pixels) != width * height * 3:
        return False
    left, top, right, bottom = TEXT_REGION
    region = b''.join(pixels[(y * width + left) * 3:(y * width + right) * 3] for y in range(top, bottom))
    return hashlib.sha256(region).hexdigest() == TEXT_REGION_SHA256
