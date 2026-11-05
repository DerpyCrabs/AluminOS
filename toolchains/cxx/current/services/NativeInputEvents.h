// SPDX-License-Identifier: MIT
#pragma once
#include <AK/Error.h>
#include <LibWebCommon/Page/InputEvent.h>
namespace AluminOS {
ErrorOr<Web::KeyEvent> native_key_event(u32 down,u32 key,u32 modifiers,u32 scalar,u32 repeat);
ErrorOr<Web::MouseEvent> native_pointer_event(u32 kind,i32 x,i32 y,u32 button,u32 buttons,u32 modifiers,i32 dx,i32 dy);
}
