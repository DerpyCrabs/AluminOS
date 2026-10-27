# Pinned system text asset

`DejaVuSans.ttf` is the actual unmodified DejaVu Sans font copied from Spark2:

- Debian package: `fonts-dejavu-core`, version `2.37-8`.
- Installed source: `/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf`.
- File length: 759720 bytes.
- SHA-256: `ae7b7855e115a5966d8b1b3f80f254ccc117ec86f9965e202ee2940453837280`.
- License: `DejaVuSans.LICENSE`, copied verbatim from
  `/usr/share/doc/fonts-dejavu-core/copyright`. Its `Files: *` Bitstream Vera
  license and public-domain DejaVu changes apply to the font. The separate
  `debian/*` section describes Debian packaging, not the TTF's license.
- Upstream: https://dejavu-fonts.github.io/

The asset is embedded by `ui/font`; no host font lookup or guest filesystem path
is used. It is for system text surfaces, not a substitute for browser Skia/fonts.

The system font now also uses [AluminOS CJK Bitmap](cjk/NOTICE.md), a pinned
OFL-licensed GNU Unifont derivative for missing CJK glyphs. Its real artwork,
source/license pins and deterministic repacking recipe are retained. It adds
970,992 bytes of read-only data and no parsed-font heap cache. Browser Skia/font
resources are independent and unchanged.
