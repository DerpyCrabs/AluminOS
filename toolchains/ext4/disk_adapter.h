/* SPDX-License-Identifier: GPL-2.0-only */
#pragma once
#include <stdint.h>
#include <stddef.h>
#if __BYTE_ORDER__ != __ORDER_LITTLE_ENDIAN__
#error Initial native ext4 port requires little-endian target
#endif
typedef uint8_t __u8;
typedef uint16_t __le16, __u16;
typedef uint32_t __le32, __u32, u32;
typedef uint64_t __le64;
typedef uint8_t u8;
#define __nonstring
#define EXT4_LABEL_MAX 16
#define EINVAL 22
#define ENOSPC 28
#define EOPNOTSUPP 95
#define cpu_to_le32(x) (x)
u32 ext4_chksum(u32, const void *, size_t);
