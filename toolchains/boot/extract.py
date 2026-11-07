#!/usr/bin/env python3
"""Verify all non-root bytes and extract the root into a NEW oracle artifact."""
import json
import sys
from pathlib import Path
from image import extract_root
if __name__=='__main__':
    image,manifest,output=map(Path,sys.argv[1:])
    extract_root(image,json.loads(manifest.read_text()),output)
