#ifndef AUREA_RUST_CALLBACKS_H
#define AUREA_RUST_CALLBACKS_H

#ifdef __cplusplus
extern "C" {
#endif

void ng_process_frames(void);
void ng_invoke_canvas_destroyed(void* canvas);
void ng_invoke_theme_changed(int dark);
void ng_invoke_file_opened(const char* path);

void ng_log_error(const char* msg);
void ng_log_warn(const char* msg);
void ng_log_info(const char* msg);
void ng_log_debug(const char* msg);
void ng_log_trace(const char* msg);

void ng_invoke_menu_callback(unsigned int id);
void ng_invoke_button_callback(unsigned int id);
void ng_invoke_tab_bar_selected(unsigned int id, int index);
void ng_invoke_tab_bar_detach(unsigned int id, int index);
void ng_invoke_sidebar_list_selected(unsigned int id, int index);
void ng_invoke_table_selected(unsigned int id, int index);
void ng_invoke_table_activated(unsigned int id, int index);
void ng_invoke_row_list_selected(unsigned int id, int index);
void ng_invoke_row_list_activated(unsigned int id, int index);

void ng_invoke_lifecycle_callback(void* window, unsigned int event_id);
/* The app's quit hook for `reason` (0 the person, 1 log out, 2 restart, 3 shut down, 4 a session
   end of unknown kind): -1 with none, 0 quit (its windows already closing), 1 keep, 2 wait for
   the platform's ..._quit_answered. */
int ng_invoke_quit_request(int reason);
void ng_invoke_window_destroyed(void* window);
/* The window closed for good, while its object lives until Rust drops it. */
void ng_invoke_window_closed(void* window);
void ng_invoke_key_event(void* window, unsigned int keycode, int pressed, unsigned int modifiers);
void ng_invoke_mouse_button(
    void* window,
    int button,
    int pressed,
    unsigned int modifiers,
    double x,
    double y,
    int click_count);
void ng_invoke_mouse_move(void* window, double x, double y, unsigned int buttons, unsigned int modifiers);
/* A scroll in logical pixels, right and up positive. `has_clicks` when a wheel gave detents in
   `clicks_x`/`clicks_y`; for NG_SCROLL_WHEEL with clicks the deltas are ignored and come from the
   clicks and the user's line. `source` is NG_SCROLL_WHEEL.., `phase` NG_SCROLL_DISCRETE..,
   `inverted` when natural scrolling is on. */
void ng_invoke_scroll(void* window, double delta_x, double delta_y, int has_clicks, double clicks_x,
                      double clicks_y, unsigned int source, unsigned int phase, int inverted,
                      unsigned int modifiers);
void ng_invoke_gesture(void* window, unsigned int kind, double value, double x, double y);
void ng_invoke_text_input(void* window, const char* text);
void ng_invoke_ime_preedit(void* window, const char* text, int cursor);
/* The input method selects text, from and to in characters from the end of the selection; `remove`
   1 also deletes it. */
void ng_invoke_ime_select(void* window, int from, int to, int remove);
void ng_invoke_focus_changed(void* window, int focused);
/* ng_platform_keyboard_state may have changed. Rust asks for it, and tells the app of real changes
   only. */
void ng_invoke_keyboard_changed(void);
void ng_invoke_cursor_entered(void* window, int entered);
/* `age`: seconds since it moved, 0 when the platform's clock is too coarse to say. */
void ng_invoke_raw_mouse_motion(void* window, double delta_x, double delta_y, double age);
void ng_invoke_pen(
    void* window,
    double x,
    double y,
    float pressure,
    float tilt_x,
    float tilt_y,
    float twist,
    unsigned int phase,
    unsigned int flags,
    unsigned int modifiers,
    double age);
void ng_invoke_file_drop(void* window, unsigned int kind, double x, double y, const char* paths);
void ng_invoke_scale_factor_changed(void* window, float scale_factor);
void ng_invoke_canvas_resized(void* canvas);

void ng_invoke_custom_callback(unsigned int id);

#ifdef __cplusplus
}
#endif

#endif
