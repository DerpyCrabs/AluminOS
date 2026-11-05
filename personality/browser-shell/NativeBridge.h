#pragma once
#include "Embedding.h"
#include <LibWebCommon/PixelUnits.h>
extern "C" {
uint32_t aluminos_shell_v1_start_desktop(uint64_t view,const uint8_t* html,size_t length);
void aluminos_shell_v1_tick(uint64_t view);
}

namespace AluminOSShell {
void refresh_desktop();
void install_menu_bindings(JS::Realm&,JS::Object&,u64);
void context_menu(u64,Web::CSSPixelPoint,String url={});
}
