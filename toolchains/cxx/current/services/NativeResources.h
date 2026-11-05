// SPDX-License-Identifier: MIT
#pragma once
#include <AK/Error.h>
#include <AK/NonnullOwnPtr.h>
#include <LibGfx/Font/SharedFontProvider.h>

namespace AluminOS {
// Call once on the initial owner, before any font access or helper launch.
// The returned provider retains the catalog's broker and its worker lifetime.
ErrorOr<NonnullOwnPtr<Gfx::SharedFontProvider>> initialize_native_resources();
}
