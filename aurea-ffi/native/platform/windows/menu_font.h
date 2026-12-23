#ifndef NATIVE_GUI_WINDOWS_MENU_FONT_H
#define NATIVE_GUI_WINDOWS_MENU_FONT_H

#include <windows.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Native menus in the app's font. Windows draws menus in its own font only, so with a native font
   set the rows are drawn here, from the parts of the menu theme. */

/* Has the rows of `menu` drawn in the font that is set now, or by Windows when there is none. */
void ng_windows_menu_use_font(HMENU menu);
/* The same for a window's bar. */
void ng_windows_menu_use_font_bar(HWND hwnd, HMENU bar);
/* The same for the last row of a menu, which was added just now. */
void ng_windows_menu_use_font_last(HMENU menu);
/* The bitmap of a row, by command id or by position. Windows gives a row drawn here the height of its
   bitmap, so those keep it elsewhere. */
HBITMAP ng_windows_menu_bitmap(HMENU menu, UINT item, BOOL by_position);
BOOL ng_windows_menu_set_bitmap(HMENU menu, UINT item, HBITMAP bitmap);
/* The font or its size changed for the bar of `hwnd`. */
void ng_windows_menu_refont(HWND hwnd);
/* Messages about rows drawn here. Gives whether it was one, with what to return for it. */
BOOL ng_windows_menu_font_message(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam, LRESULT* result);
/* The key after a single & in a row's text. */
BOOL ng_windows_menu_access_key(const wchar_t* text, wchar_t* key);

#ifdef __cplusplus
}
#endif

#endif
