// SPDX-License-Identifier: MIT
#include "NativeInputEvents.h"
namespace AluminOS {
ErrorOr<Web::KeyEvent> native_key_event(u32 down,u32 key,u32 modifiers,u32 scalar,u32 repeat)
{
    if(down>1 || repeat>1 || modifiers>31 || scalar>0x10ffff || (scalar>=0xd800 && scalar<=0xdfff))return Error::from_errno(EINVAL);
    switch(key) {
#define __ENUMERATE_KEY_CODE(name, text, value) case value: break;
        ENUMERATE_KEY_CODES
#undef __ENUMERATE_KEY_CODE
        default:return Error::from_errno(EINVAL);
    }
    Web::KeyEvent event { .type=down?Web::KeyEvent::Type::KeyDown:Web::KeyEvent::Type::KeyUp,
        .key=static_cast<Web::UIEvents::KeyCode>(key), .modifiers=static_cast<Web::UIEvents::KeyModifier>(modifiers),
        .code_point=scalar,.repeat=bool(repeat),.should_insert_text=down && scalar!=0 };
    return event;
}
ErrorOr<Web::MouseEvent> native_pointer_event(u32 kind,i32 x,i32 y,u32 button,u32 buttons,u32 modifiers,i32 dx,i32 dy)
{
    if(kind>6 || button>16 || (button && (button&(button-1))) || buttons>31 || modifiers>31)return Error::from_errno(EINVAL);
    Web::MouseEvent::Type type=Web::MouseEvent::Type::MouseMove;
    switch(kind) {
        case 0:case 5:type=Web::MouseEvent::Type::MouseDown;break;
        case 1:type=Web::MouseEvent::Type::MouseUp;break;
        case 3:type=Web::MouseEvent::Type::MouseLeave;break;
        case 4:case 6:type=Web::MouseEvent::Type::MouseWheel;break;
    }
    auto precision = kind == 6 ? Web::WheelDeltaPrecision::Precise : Web::WheelDeltaPrecision::Discrete;
    Web::MouseEvent event { .type=type,.position={x,y},.screen_position={x,y},
        .button=static_cast<Web::UIEvents::MouseButton>(button),.buttons=static_cast<Web::UIEvents::MouseButton>(buttons),
        .modifiers=static_cast<Web::UIEvents::KeyModifier>(modifiers),.wheel_delta_x=double(dx),.wheel_delta_y=double(dy),
        .wheel_tick_120ths_x=Web::wheel_tick_120ths_from_pixel_delta(dx,precision),
        .wheel_tick_120ths_y=Web::wheel_tick_120ths_from_pixel_delta(dy,precision),.wheel_delta_precision=precision,.click_count=kind==5?2:1 };
    return event;
}
}
