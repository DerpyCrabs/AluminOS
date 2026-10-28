#!/usr/bin/env python3
"""Pin original native mlibc sources and emit entry-counter-only copies."""
import argparse
import hashlib
from pathlib import Path

SOURCES = {
    'options/internal/generic/essential.cpp': ('c6fc5a880ccca6446ddc4ba7c9af4e37bdf22e026b497fdb66b08ab7f40d93a9', [
        ('size_t __mlibc_strlen_default(const char *s) {', 'Strlen', '0')]),
    'options/ansi/generic/string.cpp': ('8d2c60181c131c915c4d340367e083dfc9a8c71b41ed2b866435b479999c1c05', [
        ('int __mlibc_strcmp_default(const char *a, const char *b) {', 'Strcmp', '0'),
        ('int strncmp(const char *a, const char *b, size_t max_size) {', 'Strncmp', 'max_size'),
        ('void *memchr(const void *s, int c, size_t size) {', 'Memchr', 'size'),
        ('char *strchr(const char *s, int c) {', 'Strchr', '0'),
        ('char *strrchr(const char *s, int c) {', 'Strrchr', '0')]),
    'options/posix/generic/posix_string.cpp': ('a31cfbd9b3e7d8c8d2b266ddba8c591b4be44bfff5874ef840ba5b7399fbe571', [
        ('size_t strnlen(const char *s, size_t n) {', 'Strnlen', 'n')]),
}

def transform(relative, raw):
    pin, entries = SOURCES[relative]
    assert hashlib.sha256(raw).hexdigest() == pin, relative
    text = raw.decode()
    for anchor, category, bound in entries:
        assert text.count(anchor) == 1, anchor
        text = text.replace(anchor, anchor + '\n\tlibc_string_profile::count(libc_string_profile::Category::' + category + ', ' + bound + ');', 1)
    return '#include "string-profile.h"\n' + text

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('source', type=Path); p.add_argument('output', type=Path)
    a = p.parse_args()
    # Validate all originals before writing any transformed file.
    transformed = {r: transform(r, (a.source/r).read_bytes()) for r in SOURCES}
    for relative, text in transformed.items():
        out = a.output/relative; out.parent.mkdir(parents=True, exist_ok=True); out.write_text(text)

if __name__ == '__main__': main()
