// SPDX-License-Identifier: MIT
// Native process entry for the upstream Git command dispatcher.
#ifndef ALUMINOS_WORKLOAD_ROOT
#define ALUMINOS_WORKLOAD_ROOT "/native"
#endif
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
extern void init_git(const char **argv);
extern int cmd_main(int argc, const char **argv);
extern int common_exit(const char *file, int line, int code);
uint32_t aluminos_git_ext4_entry_v1(void)
{
    // Explicit caller policy: native components have no inherited shell mask.
    umask(0022);
    // Test commands are NUL-separated, bounded inputs on the disposable disk.
    // Each VM starts a fresh upstream process; never reenter Git after exit.
    char command[4096];
    const char *argv[33];
    FILE *file=fopen(ALUMINOS_WORKLOAD_ROOT "/git-command","rb");
    if (!file) return 253;
    size_t length=fread(command,1,sizeof(command),file);
    int bad=ferror(file) || !feof(file) || !length || command[length-1];
    if (fclose(file) || bad) return 253;
    int argc=0;
    for (size_t offset=0;offset<length;) {
        if (argc==32 || !command[offset]) return 253;
        argv[argc++]=command+offset;
        offset+=strlen(command+offset)+1;
    }
    argv[argc]=NULL;
    if (setenv("GIT_CONFIG_NOSYSTEM", "1", 1) || setenv("HOME", ALUMINOS_WORKLOAD_ROOT, 1)) return 254;
    printf("AluminOS: GIT command=%s argc=%d\n",argc>1?argv[1]:argv[0],argc);
    fflush(stdout);
    // Capture real command output on the persistent filesystem, including
    // binary cat-file output; diagnostics remain on the serial stderr stream.
    if (!freopen(ALUMINOS_WORKLOAD_ROOT "/git-output","wb",stdout)) return 252;
    init_git(argv);
    int result = cmd_main(argc, argv);
    result = common_exit(__FILE__, __LINE__, result);
    fflush(NULL);
    return (uint32_t)result;
}
