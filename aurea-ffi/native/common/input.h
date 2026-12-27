#ifndef NATIVE_GUI_INPUT_H
#define NATIVE_GUI_INPUT_H

#define NG_KEY_A 0u
#define NG_KEY_B 1u
#define NG_KEY_C 2u
#define NG_KEY_D 3u
#define NG_KEY_E 4u
#define NG_KEY_F 5u
#define NG_KEY_G 6u
#define NG_KEY_H 7u
#define NG_KEY_I 8u
#define NG_KEY_J 9u
#define NG_KEY_K 10u
#define NG_KEY_L 11u
#define NG_KEY_M 12u
#define NG_KEY_N 13u
#define NG_KEY_O 14u
#define NG_KEY_P 15u
#define NG_KEY_Q 16u
#define NG_KEY_R 17u
#define NG_KEY_S 18u
#define NG_KEY_T 19u
#define NG_KEY_U 20u
#define NG_KEY_V 21u
#define NG_KEY_W 22u
#define NG_KEY_X 23u
#define NG_KEY_Y 24u
#define NG_KEY_Z 25u

#define NG_KEY_0 26u
#define NG_KEY_1 27u
#define NG_KEY_2 28u
#define NG_KEY_3 29u
#define NG_KEY_4 30u
#define NG_KEY_5 31u
#define NG_KEY_6 32u
#define NG_KEY_7 33u
#define NG_KEY_8 34u
#define NG_KEY_9 35u

#define NG_KEY_SPACE 36u
#define NG_KEY_ENTER 37u
#define NG_KEY_ESCAPE 38u
#define NG_KEY_TAB 39u
#define NG_KEY_BACKSPACE 40u
#define NG_KEY_DELETE 41u
#define NG_KEY_INSERT 42u
#define NG_KEY_HOME 43u
#define NG_KEY_END 44u
#define NG_KEY_PAGE_UP 45u
#define NG_KEY_PAGE_DOWN 46u

#define NG_KEY_UP 47u
#define NG_KEY_DOWN 48u
#define NG_KEY_LEFT 49u
#define NG_KEY_RIGHT 50u

#define NG_KEY_F1 51u
#define NG_KEY_F2 52u
#define NG_KEY_F3 53u
#define NG_KEY_F4 54u
#define NG_KEY_F5 55u
#define NG_KEY_F6 56u
#define NG_KEY_F7 57u
#define NG_KEY_F8 58u
#define NG_KEY_F9 59u
#define NG_KEY_F10 60u
#define NG_KEY_F11 61u
#define NG_KEY_F12 62u

#define NG_KEY_SHIFT 63u
#define NG_KEY_CONTROL 64u
#define NG_KEY_ALT 65u
#define NG_KEY_META 66u

/* Punctuation / OEM keys (US layout positions). */
#define NG_KEY_MINUS 67u
#define NG_KEY_EQUALS 68u
#define NG_KEY_LEFT_BRACKET 69u
#define NG_KEY_RIGHT_BRACKET 70u
#define NG_KEY_BACKSLASH 71u
#define NG_KEY_SEMICOLON 72u
#define NG_KEY_APOSTROPHE 73u
#define NG_KEY_GRAVE 74u
#define NG_KEY_COMMA 75u
#define NG_KEY_PERIOD 76u
#define NG_KEY_SLASH 77u

#define NG_KEY_CAPS_LOCK 78u

#define NG_KEY_UNKNOWN 0xFFFFFFFFu

#define NG_MOD_SHIFT 0x1u
#define NG_MOD_CTRL 0x2u
#define NG_MOD_ALT 0x4u
#define NG_MOD_META 0x8u

/* Or'd into a mouse event's modifiers when a pen or a finger, not a mouse, moved the pointer. */
#define NG_POINTER_PEN 0x10000u
#define NG_POINTER_TOUCH 0x20000u

/* Bits of ng_platform_keyboard_state. */
#define NG_KEYBOARD_CAPS_LOCK 0x1u
#define NG_KEYBOARD_NON_LATIN 0x2u

/* What has the keyboard, for ng_platform_window_set_password_input. */
#define NG_PASSWORD_NONE 0
#define NG_PASSWORD_ANY_SOURCE 1
#define NG_PASSWORD_LATIN 2

/* Kinds of ng_invoke_gesture: a factor by which content grows, or radians it turns clockwise. */
#define NG_GESTURE_MAGNIFY 0u
#define NG_GESTURE_ROTATE 1u

/* What made a scroll, for ng_invoke_scroll. */
#define NG_SCROLL_WHEEL 0u
#define NG_SCROLL_TRACKPAD 1u
#define NG_SCROLL_TOUCH 2u

/* Where a scroll falls in its gesture. A wheel, or a system with no phases, is discrete. */
#define NG_SCROLL_DISCRETE 0u
#define NG_SCROLL_BEGAN 1u
#define NG_SCROLL_MOVED 2u
#define NG_SCROLL_ENDED 3u
#define NG_SCROLL_MOMENTUM 4u
#define NG_SCROLL_MOMENTUM_ENDED 5u

#endif
