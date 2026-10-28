#pragma once
// Linux libstdc++ headers intentionally remain hosted. -ffreestanding still
// controls compiler semantics; Linux std::mutex/math declarations are required.
#include <bits/c++config.h>
#undef _GLIBCXX_HOSTED
#define _GLIBCXX_HOSTED 1
