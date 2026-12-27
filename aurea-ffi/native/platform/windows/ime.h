#ifndef AUREA_WINDOWS_IME_H
#define AUREA_WINDOWS_IME_H

#include "common/types.h"
#include <windows.h>

int ng_windows_window_set_ime_cursor_area(NGHandle window, float x, float y, float width, float height);

/* Lets the input method compose in `window`, or detaches it so keys type as they are. */
int ng_windows_window_set_ime_allowed(NGHandle window, int allowed);

/* Cancels a composition in flight in `window`, its text already taken by the app. */
int ng_windows_window_end_ime_composition(NGHandle window);

/* Keeps the text around the caret, for the input method to convert again or read as context. */
int ng_windows_window_set_ime_text(NGHandle window, const char* text, int length, int start, int end);

/* Handles WM_IME_ for a window. */
int ng_windows_ime_message(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam, LRESULT* result);

/* Whether the input method of `hwnd` turns letter keys into its own script now. */
BOOL ng_windows_ime_types_native(HWND hwnd);

/* Commits what the input method is composing, as a press in a text box does. */
void ng_windows_ime_complete(HWND hwnd);

#endif
