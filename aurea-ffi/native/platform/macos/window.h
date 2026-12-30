#ifndef NATIVE_GUI_MACOS_WINDOW_H
#define NATIVE_GUI_MACOS_WINDOW_H

#include "common/platform_api.h"

#ifdef __OBJC__
@class NSWindow;
#endif

#ifdef __cplusplus
extern "C" {
#endif

NGHandle ng_macos_create_window(const char* title, int width, int height);
NGHandle ng_macos_create_window_with_type(const char* title, int width, int height, int window_type);
NGHandle ng_macos_create_sheet(NGHandle parent, const char* title, int width, int height);
void ng_macos_destroy_window(NGHandle handle);
void ng_macos_destroy_element(NGHandle element);
/* Tells destroy watchers on element and everything inside it that they are gone. */
void ng_macos_element_destroyed(NGHandle element);
int ng_macos_detach_element(NGHandle element);
void ng_macos_element_released_to_parent(NGHandle element);
void ng_macos_element_retain(NGHandle element);
void ng_macos_element_release(NGHandle element);
int ng_macos_element_set_change_id(NGHandle element, unsigned int id);
int ng_macos_element_set_visible(NGHandle element, int visible);
int ng_macos_element_set_min_size(NGHandle element, int width, int height);
int ng_macos_element_set_accessible_name(NGHandle element, const char* name);
int ng_macos_element_set_tooltip(NGHandle element, const char* text);
int ng_macos_box_set_spacing(NGHandle box, int spacing);
int ng_macos_box_set_padding(NGHandle box, int padding);
int ng_macos_element_set_enabled(NGHandle element, int enabled);
int ng_macos_element_watch_destroy(NGHandle element, unsigned int id);
int ng_macos_set_window_content(NGHandle window, NGHandle content);
float ng_macos_get_scale_factor(NGHandle window);
void ng_macos_window_set_scale_factor_callback(NGHandle window, ScaleFactorCallback callback);
void ng_macos_window_set_lifecycle_callback(NGHandle window);
void ng_macos_window_set_title(NGHandle window, const char* title);
int ng_macos_window_set_icon_rgba(
    NGHandle window,
    const unsigned char* rgba,
    unsigned int width,
    unsigned int height
);
void ng_macos_window_set_size(NGHandle window, int width, int height);
int ng_macos_window_set_min_size(NGHandle window, int width, int height);
void ng_macos_window_get_size(NGHandle window, int* width, int* height);
void ng_macos_window_set_position(NGHandle window, int x, int y);
void ng_macos_window_get_position(NGHandle window, int* x, int* y);
void ng_macos_window_request_close(NGHandle window);
int ng_macos_window_is_focused(NGHandle window);
int ng_macos_window_set_cursor_visible(NGHandle window, int visible);
int ng_macos_window_set_cursor_grab(NGHandle window, int mode);
int ng_macos_window_set_cursor_icon(NGHandle window, int icon);
int ng_macos_window_set_cursor_rgba(NGHandle window, const unsigned char* rgba, unsigned int width, unsigned int height, unsigned int hot_x, unsigned int hot_y);
int ng_macos_window_set_ime_cursor_area(NGHandle window, float x, float y, float width, float height);
int ng_macos_window_set_ime_allowed(NGHandle window, int allowed);

/* Drops the marked text in `window` without a result. */
int ng_macos_window_end_ime_composition(NGHandle window);
int ng_macos_window_set_shortcuts(NGHandle window, const unsigned int* keycodes, const unsigned int* modifiers, int count);
void ng_macos_window_show(NGHandle window);
void ng_macos_window_focus(NGHandle window);
void ng_macos_window_hide(NGHandle window);
int ng_macos_window_is_visible(NGHandle window);
int ng_macos_window_occlusion(NGHandle window);
NGHandle ng_macos_window_under_pointer(double* x, double* y);
int ng_macos_window_get_placement(NGHandle window, int* rect);
int ng_macos_window_request_attention(NGHandle window, int critical);
int ng_macos_window_refresh_rate(NGHandle window);
#ifdef __OBJC__
@class NSScreen;
/* In millihertz, 0 when unknown. */
int ng_macos_screen_refresh(NSScreen* screen);
#endif
int ng_macos_window_set_placement(NGHandle window, const int* rect, int maximized);
int ng_macos_window_set_fullscreen(NGHandle window, int on, int monitor);
int ng_macos_window_is_fullscreen(NGHandle window);
int ng_macos_window_move_to_monitor(NGHandle window, int monitor);
int ng_macos_window_monitor(NGHandle window);
void ng_macos_send_monitors_changed(void);
int ng_macos_fullscreen_busy(void);
void ng_macos_observe_screens(void);
int ng_macos_monitor_count(void);
int ng_macos_monitor_get(int index, int* rects, float* scale, int* millihertz, char* name, int name_cap);
NGHandle ng_macos_window_get_content_view(NGHandle window);
int ng_macos_window_use_metal_layer(NGHandle window);
int ng_macos_window_set_hide_on_close(NGHandle window, int hide);
void ng_macos_window_set_close_guard(NGHandle window, int guarded);
extern int ng_macos_hide_on_close_count;
int ng_macos_request_close_all(void);
void ng_macos_send_memory_warning(void);
/* Closes each shown window as its close button does. The number that stayed. */
int ng_macos_close_all(void);

#ifdef __cplusplus
}
#endif

#endif
