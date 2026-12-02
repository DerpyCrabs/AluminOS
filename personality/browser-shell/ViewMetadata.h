// SPDX-License-Identifier: MIT
#pragma once
#include <AK/String.h>
#include <LibWebCommon/HTML/CrossProcessId.h>
namespace AluminOSShell {
// Owned frontend observations. OS view identity is mapped by the embedding;
// upstream page IDs and document IDs are separate namespaces.
struct ViewMetadata {
    String title;
    String url;
    bool back { false }, forward { false };
    Web::HTML::CrossProcessId document;
    bool complete { false };
    bool audible { false }, muted { false };
};
}
