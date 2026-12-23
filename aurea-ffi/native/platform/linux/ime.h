#ifndef AUREA_LINUX_IME_H
#define AUREA_LINUX_IME_H

#include "common/types.h"
#include <gtk/gtk.h>

/* Gives a toplevel its input method context. */
void ng_linux_ime_attach(GtkWidget* window);

void ng_linux_ime_focus(GtkWidget* window, int focused);

/* Ends a composition on a press, as GTK's own text widgets do: the input method commits it or
   drops it, by its own setting. */
void ng_linux_ime_reset(GtkWidget* window);

/* Whether the input method is in the middle of composing text. */
int ng_linux_ime_composing(GtkWidget* window);

/* Offers a key press or release to the input method; 1 if it took it. */
int ng_linux_ime_filter(GtkWidget* window, GdkEventKey* event);

/* Whether typing goes to Aurea's input method rather than a focused native widget with its own. */
int ng_linux_ime_active(GtkWidget* window);

/* Where the window content sits inside the toplevel, in logical pixels. */
void ng_linux_content_origin(GtkWidget* window, int* x, int* y);

int ng_linux_window_set_ime_cursor_area(NGHandle window, float x, float y, float width, float height);

/* Lets the input method take keys in `window`, or keeps it out so keys type as they are. */
int ng_linux_window_set_ime_allowed(NGHandle window, int allowed);

/* Keeps the text around the caret, for the input method to read and correct. */
int ng_linux_window_set_ime_text(NGHandle window, const char* text, int length, int start, int end);

/* Ends a composition in flight in `window`, as a press does. */
int ng_linux_window_end_ime_composition(NGHandle window);

#endif
