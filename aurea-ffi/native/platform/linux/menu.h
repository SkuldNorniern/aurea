#ifndef NATIVE_GUI_LINUX_MENU_H
#define NATIVE_GUI_LINUX_MENU_H

#include "common/types.h"
#include <gtk/gtk.h>

#ifdef __cplusplus
extern "C" {
#endif

NGMenuHandle ng_linux_create_menu(void);
void ng_linux_destroy_menu(NGMenuHandle handle);
int ng_linux_attach_menu(NGHandle window, NGMenuHandle menu);
int ng_linux_add_menu_item(NGMenuHandle menu, const char* title, unsigned int id);
int ng_linux_add_menu_separator(NGMenuHandle menu);
int ng_linux_add_menu_check_item(NGMenuHandle menu, const char* title, unsigned int id, int checked, int radio);
int ng_linux_menu_item_set_enabled(NGMenuHandle menu, unsigned int id, int enabled);
int ng_linux_menu_item_set_checked(NGMenuHandle menu, unsigned int id, int checked);
int ng_linux_menu_item_set_title(NGMenuHandle menu, unsigned int id, const char* title);
int ng_linux_menu_item_set_icon(NGMenuHandle menu, unsigned int id, unsigned int width, unsigned int height, const unsigned char* rgba);
int ng_linux_menu_item_set_badge(NGMenuHandle menu, unsigned int id, const char* text);
int ng_linux_menu_item_remove(NGMenuHandle menu, unsigned int id);
int ng_linux_menu_clear(NGMenuHandle menu);
int ng_linux_menu_move_last(NGMenuHandle menu, unsigned int index);
NGMenuHandle ng_linux_create_submenu(NGMenuHandle parent_menu, const char* title);
int ng_linux_window_set_menu_bar_visible(NGHandle window, int visible);
int ng_linux_window_menu_bar_visible(NGHandle window);
int ng_linux_menu_set_submenu_title(NGMenuHandle parent, NGMenuHandle submenu, const char* title);
int ng_linux_handle_menu_shortcut(NGHandle window, unsigned int keycode, unsigned int modifiers);
/* Key press and release the menu bar may take; 1 when it did and the window stops there. */
int ng_linux_menu_key_press(GtkWidget* widget, GdkEventKey* event, unsigned int keycode, unsigned int mods);
int ng_linux_menu_key_release(GtkWidget* widget, GdkEventKey* event);
/* A window is going away: its menu table entries are forgotten. */
void ng_linux_menu_window_destroyed(GtkWidget* widget);

#ifdef __cplusplus
}
#endif

#endif
