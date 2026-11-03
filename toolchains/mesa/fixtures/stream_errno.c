/* SPDX-License-Identifier: MIT */
#include <errno.h>

void aluminos_mesa_test_errno(int value)
{
    errno = value;
}
