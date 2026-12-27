#ifndef AUREA_LINUX_KEYBOARD_H
#define AUREA_LINUX_KEYBOARD_H

#include <gtk/gtk.h>

/* Hears Caps Lock and layout changes. Call once, after GTK started. */
void ng_linux_watch_keyboard(void);

/* Notes the layout a key was pressed under: GTK has no call that asks for it. */
void ng_linux_keyboard_key(GdkEventKey* event);

/* NG_KEYBOARD_* bits. */
unsigned int ng_linux_keyboard_state(void);

#endif
