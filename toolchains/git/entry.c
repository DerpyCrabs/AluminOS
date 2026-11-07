// SPDX-License-Identifier: MIT
// Native process entry for the upstream Git command dispatcher.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
extern void init_git(const char **argv);
extern int cmd_main(int argc, const char **argv);
extern int common_exit(const char *file, int line, int code);
uint32_t aluminos_native_entry_v1(void)
{
    const char *argv[] = {"/bin/git", "init", "--bare", "--template=", "--initial-branch=main", "/native/repository", NULL};
    if (setenv("GIT_CONFIG_NOSYSTEM", "1", 1) || setenv("HOME", "/native", 1)) return 254;
    puts("AluminOS: GIT init starting");
    init_git(argv);
    int result = cmd_main(6, argv);
    result = common_exit(__FILE__, __LINE__, result);
    fflush(NULL);
    return (uint32_t)result;
}
