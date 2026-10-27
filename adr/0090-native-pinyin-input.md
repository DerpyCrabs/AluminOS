# ADR0090: Physical system pinyin input in the native text guest

Status: implemented; guest evidence recorded in tests/pinyin-guest/README.md.

The native seat controller uses Ctrl+Space to switch the existing system
Interaction between Latin and the bounded PinyinTest engine. Only a fresh Space
press toggles; duplicate presses and repeats do not. Mode changes cancel pending
composition through the existing Editor/service API. Focus and clipboard remain
owned by the same Interaction instance. No application-specific IME is added.

The text guest displays the selected mode and shortcut beneath each editor. Its
existing Latin acute scenario now continues with physical mode switching,
`nihao` preedit, Space commitment to `你好`, and selection/copy/paste of
`café 你好` into the second editor. Genuine system font CJK fallback supplies
Chinese glyphs. This is two native editor windows, not a terminal or browser
interaction claim.

The existing single QMP pump requires 46 ordered acknowledged commands and four
capture barriers: blank, acute preedit, pinyin preedit, and final. Serial document
state and bounded raster checks are complementary; the pixel checker is not a
glyph-exact oracle. Real captures must be visually inspected. Clean acknowledged
host quit, process status, existing boot/component checks and provenance remain
required. No timing or lifecycle check is relaxed.

Focused verification covers shortcut repeat suppression, composition cancellation,
actual guest State transitions, capture ordering, missing/stale captures, and mode
label/text geometry. The first checker run exposed overlapping label/text regions;
its failed log is retained, and the corrected regions are disjoint. No unsafe
code was added. Only x86 guest work is authorized at present.
