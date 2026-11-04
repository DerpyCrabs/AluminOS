#!/usr/bin/env python3
"""Publish genuine dependency build-script headers from a successful Cargo receipt."""
import argparse
import json
from pathlib import Path


def sync(receipt, crate, output, headers):
    data = json.loads(receipt.read_text())
    if data['exit_code'] != 0:
        raise ValueError('Failed Cargo build')
    source = Path(data['build_scripts'][crate])
    for name in headers:
        relative = Path(name)
        if relative.is_absolute() or '..' in relative.parts:
            raise ValueError('Invalid header path')
        content = (source / relative).read_bytes()
        destination = output / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        if not destination.exists() or destination.read_bytes() != content:
            destination.write_bytes(content)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--receipt', type=Path, required=True)
    parser.add_argument('--crate', required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('headers', nargs='+')
    args = parser.parse_args()
    sync(args.receipt, args.crate, args.output, args.headers)
