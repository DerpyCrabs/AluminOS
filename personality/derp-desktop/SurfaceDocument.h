// SPDX-License-Identifier: MIT
#pragma once
#include <AK/StringView.h>
namespace AluminOSDerp {
inline constexpr auto surface_document = R"HTML(<!doctype html><html lang="en"><head><meta charset="UTF-8"><meta name="viewport" content="width=device-width,initial-scale=1"><link rel="icon" href="data:,"><title>Derp</title></head><body><div id="root"></div><script>document.addEventListener("aluminos-native-ready", () => window.derpSurface.attach(), {once:true})</script></body></html>)HTML"sv;
}
