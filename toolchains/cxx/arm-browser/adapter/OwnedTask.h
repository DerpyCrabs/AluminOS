#pragma once
#include <aluminos/browser-v1.h>
#include <AK/StdLibExtras.h>
namespace AluminOSBrowser {
template<typename F>
AluminosBrowserTask owned_task(F function)
{
    auto* capture = new F(move(function));
    return { capture,
        [](void* p) { (*static_cast<F*>(p))(); },
        [](void* p) { delete static_cast<F*>(p); } };
}
}
