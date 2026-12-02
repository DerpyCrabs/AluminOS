#include "common.h"

static HANDLE open_image(const char *path)
{
    return CreateFileA(path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING,
                       FILE_ATTRIBUTE_NORMAL, NULL);
}

void mainCRTStartup(void)
{
    enum { pages = 8192, stride = 4096 / sizeof(DWORD) };
    LONGLONG frequency = clock_frequency(), start = clock_ticks();
    volatile DWORD *memory = VirtualAlloc(NULL, pages * 4096, MEM_RESERVE | MEM_COMMIT,
                                          PAGE_READWRITE);
    if (!memory) fail("VirtualAlloc failed", 1);
    for (unsigned i = 0; i < pages; ++i) memory[i * stride] = i + 1;
    ULONGLONG checksum = 0;
    for (unsigned i = 0; i < pages; ++i) {
        unsigned page = (i * 4051) % pages;
        DWORD value = memory[page * stride];
        if (value != page + 1) fail("Page mismatch", 2);
        checksum += value;
    }
    LONGLONG elapsed = clock_ticks() - start;
    if (checksum != pages * (pages + 1ULL) / 2 || elapsed < 0) fail("Invalid scan", 3);
    if (!VirtualFree((void *)memory, 0, MEM_RELEASE)) fail("VirtualFree failed", 4);

    HANDLE file = open_image("/native/win64/hello_pe.exe");
    if (file == INVALID_HANDLE_VALUE) file = open_image("hello_pe.exe");
    if (file == INVALID_HANDLE_VALUE) fail("Open image failed", 5);
    LARGE_INTEGER size, offset;
    unsigned char header[64];
    DWORD count;
    if (!GetFileSizeEx(file, &size) || size.QuadPart <= 1024 ||
        !ReadFile(file, header, sizeof(header), &count, NULL) || count != sizeof(header) ||
        !mem_eq(header, "MZ", 2)) fail("Invalid DOS header", 6);
    offset.QuadPart = header[60] | (header[61] << 8) | (header[62] << 16) |
                      ((DWORD)header[63] << 24);
    if (offset.QuadPart < 64 || offset.QuadPart > size.QuadPart - 4 ||
        !SetFilePointerEx(file, offset, NULL, FILE_BEGIN) ||
        !ReadFile(file, header, 4, &count, NULL) || count != 4 ||
        !mem_eq(header, "PE\0\0", 4)) fail("Invalid PE signature", 7);
    CloseHandle(file);
    write_str("WIN64-M1 valloc_stream_bench alloc32m_us=");
    write_u64(elapsed * 1000000 / frequency);
    write_str(" file_bytes=");
    write_u64(size.QuadPart);
    write_str("\nWIN64-M1 valloc_stream_bench PASS\n");
    ExitProcess(0);
}
