#ifndef NATIVE_GUI_LINUX_CHROME_H
#define NATIVE_GUI_LINUX_CHROME_H

#include "common/platform_api.h"
#include <gtk/gtk.h>

int ng_linux_window_set_title_bar(NGHandle window, int custom);
int ng_linux_window_command(NGHandle window, int command);
/* A press on the edge of a window whose title bar the app draws resizes it: TRUE when it did. */
gboolean ng_linux_chrome_press(GtkWidget* window, GdkEventButton* event);
/* Shows the resize cursor on such an edge: TRUE while the pointer is on one. */
gboolean ng_linux_chrome_motion(GtkWidget* window, GdkEventMotion* event);
/* Sets the app's cursor, NULL for the arrow; an edge's own cursor shows over it. */
void ng_linux_apply_cursor(GtkWidget* window, GdkCursor* cursor);

#endif
