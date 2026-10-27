# 0066: Bounded boot resource archive import

Status: implemented parser; boot/resource installation integration pending.

Ladybird's real entry requires the pinned 77-file, 6,562,808-byte resource
bundle from ADR0064. Use its standard USTAR archive as a boot image input, then
copy authenticated files into the existing native filesystem before publishing
browser capabilities. This is a file format at the boot/storage boundary, not
a component transport or a kernel POSIX service.

`aluminos_filesystem::archive::parse(bytes, max_files, max_file_bytes)` validates
the complete bounded archive and returns owned canonical absolute paths with
borrowed payloads. It accepts only regular USTAR files, verifies checksums and
checked extents, rejects links/devices/duplicates/traversal and requires zero
padding plus two terminal zero blocks. Directory entries, PAX/GNU extensions,
base-256 numbers and general tar extraction are deliberately unsupported: the
pinned generator emits none. Parent authenticates module bytes and applies
an overall size bound before parsing. No parse result grants memory authority.

The payload borrow avoids a temporary second copy of the 6.6 MB bundle. Parent
must retain its boot backing until `Backend::install_resources` copies the
files into owned RAMFS storage. Installation must be atomic and precede any
file/stdio capability publication. This parser changes neither the Filesystem
trait nor the future ext4 backend contract. All code is safe and architecture
independent; allocation runs under the existing native allocation mask.

Verification was confined to Spark3, eight jobs maximum. The missing API test
failed first. Four focused tests then passed, including the actual pinned
`resources.tar` transferred directly from Spark2, all 77 payloads and total
length. Other cases cover borrowed payload identity, empty files, prefix names,
capacity/size limits, duplicate and traversal paths, truncation, checksum,
unsupported type/base-256, trailing garbage and huge checked extents. The x86
freestanding release library compiled. No local tests/builds or guest runs.
Logs and tested source hashes are in `services/filesystem/evidence/archive/`;
remote fixture is `spark-3:/tmp/aluminos-resource-archive`.

This proves archive parsing only. It does not prove browser fonts, palette,
resource installation, guest rendering or full filesystem persistence.
