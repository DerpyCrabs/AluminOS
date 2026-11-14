/* SPDX-License-Identifier: MIT */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

extern int aluminos_vkquake_main(int, char **);
uint32_t aluminos_vkquake_entry_v1(void)
{
    /* Launch policy lives on the mounted volume, separate from the executable
     * and copyrighted assets. The runner writes bounded NUL-separated argv. */
    char command[4096];
    char *argv[33];
    FILE *file = fopen("/native/quake-command", "rb");
    if (!file) return 253;
    size_t length = fread(command, 1, sizeof(command), file);
    int bad = ferror(file) || !feof(file) || !length || command[length - 1];
    if (fclose(file) || bad) return 253;
    int argc = 0;
    for (size_t offset = 0; offset < length;) {
        if (argc == 32 || !command[offset]) return 253;
        argv[argc++] = command + offset;
        offset += strlen(command + offset) + 1;
    }
    argv[argc] = NULL;
    setvbuf(stdout, NULL, _IONBF, 0);
    setvbuf(stderr, NULL, _IONBF, 0);
    umask(0022);
    /* The application runs as the desktop user. /native contains read-only
     * installed assets; user preferences/caches need the writable home. */
    if (setenv("HOME", "/home/browser", 1)) return 254;
    printf("AluminOS: vkQuake native entry argc=%d\n", argc);
    fflush(stdout);
    return (uint32_t)aluminos_vkquake_main(argc, argv);
}
