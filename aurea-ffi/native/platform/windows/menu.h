#ifndef NATIVE_GUI_WINDOWS_MENU_H
#define NATIVE_GUI_WINDOWS_MENU_H

#include "common/types.h"
#include <windows.h>

#ifdef __cplusplus
extern "C" {
#endif

/* What the menu leaves of a key message: WindowProc goes on, hands it to DefWindowProc, or returns 0. */
#define NG_MENU_KEY_PASS 0
#define NG_MENU_KEY_DEFAULT 1
#define NG_MENU_KEY_TAKEN 2

/* Key messages the menu bar may take; NG_MENU_KEY_* says what WindowProc does next. */
int ng_windows_menu_key_down(HWND hwnd, UINT msg, WPARAM wParam, unsigned int keycode, unsigned int modifiers);
int ng_windows_menu_key_up(HWND hwnd, UINT msg, WPARAM wParam);
/* Posted when the menu loop of a bar shown for one Alt press ends; the window then hides it. */
#define NG_WM_MENU_PEEK_END (WM_APP + 0x4D)
/* Another input came in, so a lone Alt press is no more. */
void ng_windows_menu_alt_cancel(HWND hwnd);
/* The menu loop ended: a bar shown for it is to be hidden again. */
void ng_windows_menu_loop_exit(HWND hwnd);
/* NG_WM_MENU_PEEK_END arrived. */
void ng_windows_menu_peek_end(HWND hwnd);
/* A WM_COMMAND with no window control: a menu item's id. */
void ng_windows_menu_command(unsigned int command_id, LPARAM lParam);

NGMenuHandle ng_windows_create_menu(void);
void ng_windows_destroy_menu(NGMenuHandle handle);
int ng_windows_attach_menu(NGHandle window, NGMenuHandle menu);
int ng_windows_window_set_menu_bar_visible(NGHandle window, int visible);
int ng_windows_window_menu_bar_visible(NGHandle window);
int ng_windows_menu_set_submenu_title(NGMenuHandle parent, NGMenuHandle submenu, const char* title);
int ng_windows_add_menu_item(NGMenuHandle menu, const char* title, unsigned int id);
int ng_windows_add_menu_separator(NGMenuHandle menu);
NGMenuHandle ng_windows_create_submenu(NGMenuHandle parent_menu, const char* title);
int ng_windows_add_menu_check_item(NGMenuHandle menu, const char* title, unsigned int id, int checked, int radio);
int ng_windows_menu_item_set_enabled(NGMenuHandle menu, unsigned int id, int enabled);
int ng_windows_menu_item_set_checked(NGMenuHandle menu, unsigned int id, int checked);
int ng_windows_menu_item_set_title(NGMenuHandle menu, unsigned int id, const char* title);
int ng_windows_menu_item_set_icon(NGMenuHandle menu, unsigned int id, unsigned int width, unsigned int height, const unsigned char* rgba);
int ng_windows_menu_item_set_badge(NGMenuHandle menu, unsigned int id, const char* text);
int ng_windows_menu_item_remove(NGMenuHandle menu, unsigned int id);
int ng_windows_menu_clear(NGMenuHandle menu);
int ng_windows_menu_move_last(NGMenuHandle menu, unsigned int index);
int ng_windows_handle_menu_shortcut(NGHandle window, unsigned int keycode, unsigned int modifiers);
int ng_windows_menu_takes_key(NGHandle window, unsigned int key);
int ng_windows_menu_has_shortcut(NGHandle window, unsigned int keycode, unsigned int modifiers);

#ifdef __cplusplus
}
#endif

#endif
