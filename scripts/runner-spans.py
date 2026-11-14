#!/usr/bin/env python3
"""Metadata-only monotonic stage records; never serialize command arguments."""
import json
import sys
import time


def record(path, stage, started, result):
    row = dict(stage=stage, duration_ns=max(0, time.monotonic_ns()-int(started)), result=int(result))
    with open(path, 'a') as stream:
        stream.write(json.dumps(row)+'\n')


if __name__ == '__main__':
    if sys.argv[1] == 'now':
        print(time.monotonic_ns())
    else:
        record(*sys.argv[2:])
