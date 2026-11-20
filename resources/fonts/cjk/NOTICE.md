# AluminOS CJK Bitmap

Format-converted subset of GNU Unifont 18.0.01, modified 2026-10-27.
The glyph artwork is unchanged. This derivative font is distributed under
SIL Open Font License 1.1 (see OFL-1.1.txt); it is not covered by the Rust
crate's MIT code license. Upstream COPYING and README are retained verbatim.

Upstream font copyright (font/Makefile in the pinned source release):

Copyright (C) 1998-2026 Roman Czyborra, Paul Hardy,
Qianqian Fang, Andrew Miller, Johnnie Weaver, David Corbett,
Ælla Chiana Moskopp, Rebecca Bettencourt, Minseo Lee, Ho-Seok Ee, et al.
License: SIL Open Font License version 1.1 and GPLv2+:
GNU GPL version 2 or later <http://gnu.org/licenses/gpl.html>
with the GNU Font Embedding Exception.

## Provenance and reproduction

Official project and licensing: https://unifoundry.com/unifont/index.html

Downloaded on Spark3 over HTTPS:

- `https://unifoundry.com/pub/unifont/unifont-18.0.01/font-builds/unifont-18.0.01.hex.gz`
  SHA256 `e66385c79a0b8b24a466f3129930e08a966a935b4bf3b28c6bb17a9df9bf791d`.
- `https://unifoundry.com/pub/unifont/unifont-18.0.01/unifont-18.0.01.tar.gz`
  SHA256 `eab60847aac34c8768765cecc7821faf50de2636187b452b9b5fa50a12b00bc3`.
  The full source tar remains in the recorded Spark evidence directory. No
  signature-validation claim; these are HTTPS-obtained, frozen content pins.

`plane00-unassigned.hex`, COPYING, OFL-1.1.txt and README were extracted from
that source tar. The exact upstream gzipped glyph source is retained here.

Run on a Spark checkout:

```sh
python3 toolchains/fonts/cjk-bitmap.py resources/fonts/cjk
python3 toolchains/fonts/cjk-bitmap.py resources/fonts/cjk --check
```

The converter authenticates both source hashes and packs U+3000–U+9FFF,
U+F900–U+FAFF and U+FF00–U+FFEF. It excludes upstream unassigned-codepoint
placeholder glyphs. This covers CJK punctuation, kana, ideograph extensions A,
unified/compatibility ideographs and full/halfwidth forms. It is not the whole
Unicode font, Hangul syllables, supplementary CJK or a shaping implementation.

`aluminos-cjk-bitmap.bin`: 970,992 bytes, SHA256
`f1f312819681eea8d9913334372097b34169296fc34944973016eaac5693d659`.
Each codepoint has a 33-byte record: width 0 (absent), 8 or 16, then 16 big-endian
16-bit rows with the high bit leftmost. Original 8-bit rows are zero-padded on
the right. Ranges are concatenated in the order above. Runtime lookup is bounded
and allocation-free; only the table is embedded, not the gzipped source.

The boot console uses the 8×16 glyphs U+0020 through U+007E from the same
Unifont source. `boot-ascii.bin` contains their unmodified bitmap bytes in
ascending code point order, most significant bit first in each row.
