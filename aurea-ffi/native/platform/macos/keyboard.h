#ifndef NATIVE_GUI_MACOS_KEYBOARD_H
#define NATIVE_GUI_MACOS_KEYBOARD_H

#import <Cocoa/Cocoa.h>
#include "common/types.h"

/* Hears input source changes, and the app going to and from the front. Call once. */
void ng_macos_watch_keyboard(void);

/* NG_KEYBOARD_* bits. */
unsigned int ng_macos_keyboard_state(void);

/* Tells whether a password field has the keyboard in `window`: NG_PASSWORD_*. */
int ng_macos_window_set_password_input(NGHandle window, int mode);

/* Keeps other programs from reading the keys while a password field of the key window has the
   keyboard, and lets them again after. Call when the key window changes. */
void ng_macos_secure_input_update(void);

#endif
