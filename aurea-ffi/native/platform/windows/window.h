#ifndef NATIVE_GUI_WINDOWS_WINDOW_H
#define NATIVE_GUI_WINDOWS_WINDOW_H

#include "common/platform_api.h"
#include <windows.h>

#ifdef __cplusplus
extern "C" {
#endif

NGHandle ng_windows_create_window(const char* title, int width, int height);
NGHandle ng_windows_create_window_with_type(const char* title, int width, int height, int window_type);
NGHandle ng_windows_create_sheet(NGHandle parent, const char* title, int width, int height);
/* Gives a sheet's owner its input and focus back; called before the sheet hides or goes. */
void ng_windows_sheet_release(void* hwnd);
void ng_windows_destroy_window(NGHandle handle);
void ng_windows_destroy_element(NGHandle element);
int ng_windows_detach_element(NGHandle element);
void ng_windows_window_show(NGHandle window);
void ng_windows_window_focus(NGHandle window);
void ng_windows_window_hide(NGHandle window);
int ng_windows_window_is_visible(NGHandle window);
int ng_windows_window_occlusion(NGHandle window);
NGHandle ng_windows_window_under_pointer(double* x, double* y);
int ng_windows_window_get_placement(NGHandle window, int* rect);
int ng_windows_window_request_attention(NGHandle window, int critical);
int ng_windows_window_refresh_rate(NGHandle window);
int ng_windows_window_set_placement(NGHandle window, const int* rect, int maximized);
int ng_windows_window_set_fullscreen(NGHandle window, int on, int monitor);
int ng_windows_window_is_fullscreen(NGHandle window);
int ng_windows_window_move_to_monitor(NGHandle window, int monitor);
int ng_windows_window_monitor(NGHandle window);
int ng_windows_set_window_content(NGHandle window, NGHandle content);
float ng_windows_get_scale_factor(NGHandle window);
void ng_windows_window_set_scale_factor_callback(NGHandle window, ScaleFactorCallback callback);
int ng_windows_window_set_scale_override(NGHandle window, float scale);
void ng_windows_window_set_lifecycle_callback(NGHandle window);
void ng_windows_window_set_title(NGHandle window, const char* title);
int ng_windows_window_set_icon_rgba(
    NGHandle window,
    const unsigned char* rgba,
    unsigned int width,
    unsigned int height
);
HICON ng_windows_icon_from_rgba(const unsigned char* rgba, unsigned int width, unsigned int height);
int ng_windows_window_set_hide_on_close(NGHandle window, int hide);
void ng_windows_window_set_close_guard(NGHandle window, int guarded);
void ng_windows_window_set_size(NGHandle window, int width, int height);
int ng_windows_window_set_min_size(NGHandle window, int width, int height);
void ng_windows_window_get_size(NGHandle window, int* width, int* height);
void ng_windows_window_set_position(NGHandle window, int x, int y);
void ng_windows_window_get_position(NGHandle window, int* x, int* y);
void ng_windows_window_request_close(NGHandle window);
int ng_windows_window_is_focused(NGHandle window);
int ng_windows_window_set_cursor_visible(NGHandle window, int visible);
int ng_windows_window_set_cursor_grab(NGHandle window, int mode);
int ng_windows_window_set_cursor_icon(NGHandle window, int icon);
int ng_windows_window_set_cursor_rgba(NGHandle window, const unsigned char* rgba, unsigned int width, unsigned int height, unsigned int hot_x, unsigned int hot_y);
void ng_windows_cursor_grab_activate(void* hwnd, int active);
void ng_windows_cursor_grab_refresh(void* hwnd);
void ng_windows_release_window_input(void* hwnd);
void* ng_windows_window_cursor(NGHandle window);
NGHandle ng_windows_window_get_content_view(NGHandle window);

#ifdef __cplusplus
}
#endif

#endif
