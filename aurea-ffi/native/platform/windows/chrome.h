#ifndef NATIVE_GUI_WINDOWS_CHROME_H
#define NATIVE_GUI_WINDOWS_CHROME_H

#include "window_state.h"

#ifdef __cplusplus
extern "C" {
#endif

int ng_windows_window_set_title_bar(NGHandle window, int custom);
int ng_windows_window_command(NGHandle window, int command);
int ng_windows_window_set_maximize_area(NGHandle window, const float* rect);
/* What the content at a screen point (a WM_NCHITTEST lParam) is under a title bar the app draws:
   the top edge, the maximize button or HTCLIENT. */
int ng_windows_chrome_hit(HWND hwnd, LPARAM point);
/* A window message a title bar the app draws answers itself, with `result` its answer. */
BOOL ng_windows_chrome_message(NGWindow* w, UINT msg, WPARAM wParam, LPARAM lParam, LRESULT* result);

#ifdef __cplusplus
}
#endif

#endif
