#!/usr/bin/env python3
"""Compatibility entry: current verification is x86-only; no ARM builds."""
import pathlib, runpy
runpy.run_path(str(pathlib.Path(__file__).with_name('verify-x86.py')), run_name='__main__')
