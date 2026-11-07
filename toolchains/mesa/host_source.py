"""Rotate revision-dependent host outputs together, preserving old evidence."""
import json
from pathlib import Path
import tempfile
from prepare import prepare

# Every consumer of host-source must use bindings/libraries from the same tree.
OUTPUTS = ('host-source', 'host-build', 'nak-host-build', 'compiler-no-std-host',
           'nak-no-std-host', 'host-generator-test', 'nak-host-result.json')


def ensure_host_source(work: Path, archive: Path, pin: dict) -> Path:
    source = work / 'host-source'
    receipt = source / 'aluminos-source.json'
    if receipt.is_file():
        try:
            if json.loads(receipt.read_text()) == pin:
                return source
        except (ValueError, UnicodeError):
            pass
    # Authenticate and extract first. A corrupt download must not invalidate a
    # usable old cache or erase the evidence of an earlier build failure.
    with tempfile.TemporaryDirectory(prefix='.host-source-', dir=work) as staging:
        prepared = Path(staging) / 'source'
        prepare(archive, prepared, pin)
        retained = [work / name for name in OUTPUTS if (work / name).exists()]
        if retained:
            previous = Path(tempfile.mkdtemp(prefix='retired-host-', dir=work))
            for path in retained:
                path.rename(previous / path.name)
        prepared.rename(source)
    return source
