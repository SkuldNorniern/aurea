#include "android/android.h"
#include "android/window.h"
#include "common/errors.h"
#include "common/platform_api.h"
#include <stdlib.h>

extern jobject g_activity;

/* Calls the Activity's `name()Z`: 1 or 0, or -1 when there is no Activity to ask. */
static int activity_flag(const char* name) {
    JNIEnv* env = ng_android_jni_env();
    if (!env || !g_activity) return -1;
    jclass activity_class = (*env)->GetObjectClass(env, g_activity);
    jmethodID method = activity_class ? (*env)->GetMethodID(env, activity_class, name, "()Z") : NULL;
    int out = -1;
    if (method) out = (*env)->CallBooleanMethod(env, g_activity, method) ? 1 : 0;
    if ((*env)->ExceptionCheck(env)) {
        (*env)->ExceptionClear(env);
        out = -1;
    }
    if (activity_class) (*env)->DeleteLocalRef(env, activity_class);
    return out;
}

/* Calls the Activity's `name()V` from the UI thread. */
static void activity_call(const char* name) {
    JNIEnv* env = ng_android_jni_env();
    if (!env || !g_activity) return;
    jclass activity_class = (*env)->GetObjectClass(env, g_activity);
    jmethodID method = activity_class ? (*env)->GetMethodID(env, activity_class, name, "()V") : NULL;
    if (method) (*env)->CallVoidMethod(env, g_activity, method);
    if ((*env)->ExceptionCheck(env)) (*env)->ExceptionClear(env);
    if (activity_class) (*env)->DeleteLocalRef(env, activity_class);
}

int ng_platform_reduced_motion(void) {
    return activity_flag("reducedMotionFromNative") == 1;
}

/* The Activity's `doubleClickMsFromNative()I`, or 500 when there is none. */
void ng_platform_double_click(unsigned int* ms, float* distance) {
    *ms = 500;
    *distance = 4.0f;
    JNIEnv* env = ng_android_jni_env();
    if (!env || !g_activity) return;
    jclass activity_class = (*env)->GetObjectClass(env, g_activity);
    jmethodID method = activity_class ? (*env)->GetMethodID(env, activity_class, "doubleClickMsFromNative", "()I") : NULL;
    if (method) {
        jint gap = (*env)->CallIntMethod(env, g_activity, method);
        if (!(*env)->ExceptionCheck(env) && gap > 0) *ms = (unsigned int)gap;
    }
    if ((*env)->ExceptionCheck(env)) (*env)->ExceptionClear(env);
    if (activity_class) (*env)->DeleteLocalRef(env, activity_class);
}

int ng_platform_wheel_lines(void) {
    return 3;
}

void ng_platform_beep(void) {
    activity_call("beepFromNative");
}

int ng_platform_set_native_font(const char* family, float size, int weight, int italic) {
    (void)family;
    (void)size;
    (void)weight;
    (void)italic;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_add_native_font(const unsigned char* data, size_t len) {
    (void)data;
    (void)len;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_prefers_dark(void) {
    return activity_flag("darkFromNative");
}

int ng_platform_locales(char* buf, int cap) {
    (void)buf;
    (void)cap;
    return 0;
}

int ng_platform_init(void) {
    return ng_android_init();
}

void ng_platform_cleanup(void) {
    ng_android_cleanup();
}

NGHandle ng_platform_create_window(const char* title, int width, int height) {
    return ng_android_create_window(title, width, height);
}

NGHandle ng_platform_create_window_with_type(const char* title, int width, int height, int window_type) {
    (void)window_type;
    return ng_android_create_window(title, width, height);
}

void ng_platform_destroy_window(NGHandle handle) {
    ng_android_destroy_window(handle);
}

void ng_platform_window_show(NGHandle window) {
    (void)window;
}

/* Android has one window per Activity, so focus is the surface taking keys. */
void ng_platform_window_focus(NGHandle window) {
    if (window) activity_call("focusFromNative");
}

void ng_platform_window_hide(NGHandle window) {
    (void)window;
}

void ng_platform_window_set_close_guard(NGHandle window, int guarded) {
    (void)window;
    (void)guarded;
}

int ng_platform_window_is_visible(NGHandle window) {
    (void)window;
    return 1;
}

int ng_platform_window_occlusion(NGHandle window) {
    (void)window;
    return 0;
}

NGMenuHandle ng_platform_create_menu(void) {
    return ng_android_create_menu();
}

void ng_platform_destroy_menu(NGMenuHandle handle) {
    ng_android_destroy_menu(handle);
}

void ng_platform_button_invalidate(NGHandle _button) {
    (void)_button;
}

void ng_platform_label_invalidate(NGHandle _label) {
    (void)_label;
}

int ng_platform_label_set_style(NGHandle label, int style) {
    (void)label;
    (void)style;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_label_set_text(NGHandle _label, const char* _text) {
    (void)_label;
    (void)_text;
    return NG_ERROR_UNSUPPORTED;
}

void ng_platform_box_invalidate(NGHandle _box) {
    (void)_box;
}

NGHandle ng_platform_create_scroll_view(void) {
    return NULL;
}

int ng_platform_scroll_view_set_content(NGHandle scroll, NGHandle element) {
    (void)scroll;
    (void)element;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_scroll_view_set_scrollbar(NGHandle scroll, int policy) {
    (void)scroll;
    (void)policy;
    return NG_ERROR_UNSUPPORTED;
}

NGHandle ng_platform_create_split_view(int is_vertical) {
    (void)is_vertical;
    return NULL;
}

int ng_platform_split_view_add(NGHandle _split, NGHandle _element) {
    (void)_split;
    (void)_element;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_split_view_set_divider_position(NGHandle _split, int _index, float _pos) {
    (void)_split;
    (void)_index;
    (void)_pos;
    return NG_ERROR_UNSUPPORTED;
}

void ng_platform_text_editor_invalidate(NGHandle _h) {
    (void)_h;
}

void ng_platform_text_view_invalidate(NGHandle _h) {
    (void)_h;
}

NGHandle ng_platform_create_text_field(void) {
    return NULL;
}

void ng_platform_canvas_invalidate_rect(NGHandle _canvas, float _x, float _y, float _w, float _h) {
    (void)_canvas;
    (void)_x;
    (void)_y;
    (void)_w;
    (void)_h;
}

void ng_platform_canvas_update_buffer(NGHandle _canvas, const unsigned char* _buf, unsigned int _size, unsigned int _w, unsigned int _h) {
    (void)_canvas;
    (void)_buf;
    (void)_size;
    (void)_w;
    (void)_h;
}

void ng_platform_canvas_get_size(NGHandle _canvas, unsigned int* width, unsigned int* height) {
    (void)_canvas;
    if (width) *width = 0;
    if (height) *height = 0;
}

void ng_platform_canvas_get_pixel_size(NGHandle _canvas, unsigned int* width, unsigned int* height) {
    (void)_canvas;
    if (width) *width = 0;
    if (height) *height = 0;
}

NGHandle ng_platform_canvas_get_window(NGHandle _canvas) {
    (void)_canvas;
    return NULL;
}

void ng_platform_canvas_set_gpu_owned(NGHandle canvas, int gpu_owned) {
    (void)canvas;
    (void)gpu_owned;
}

NGHandle ng_platform_canvas_get_native_handle(NGHandle _canvas) {
    (void)_canvas;
    return NULL;
}

int ng_platform_canvas_get_xcb_handle(NGHandle _canvas, uint32_t* _xcb_window, void** _xcb_connection) {
    (void)_canvas;
    (void)_xcb_window;
    (void)_xcb_connection;
    return NG_ERROR_PLATFORM_SPECIFIC;
}

int ng_platform_canvas_get_wayland_handle(NGHandle _canvas, void** _surface, void** _display) {
    (void)_canvas;
    (void)_surface;
    (void)_display;
    return NG_ERROR_PLATFORM_SPECIFIC;
}

NGHandle ng_platform_window_get_content_view(NGHandle _window) {
    (void)_window;
    return NULL;
}

void ng_platform_window_set_position(NGHandle _window, int _x, int _y) {
    (void)_window;
    (void)_x;
    (void)_y;
}

void ng_platform_window_get_position(NGHandle _window, int* _x, int* _y) {
    (void)_window;
    if (_x) *_x = 0;
    if (_y) *_y = 0;
}

int ng_platform_window_get_xcb_handle(NGHandle _window, uint32_t* _xcb_window, void** _xcb_connection) {
    (void)_window;
    (void)_xcb_window;
    (void)_xcb_connection;
    return NG_ERROR_PLATFORM_SPECIFIC;
}

int ng_platform_window_get_wayland_handle(NGHandle _window, void** _surface, void** _display) {
    (void)_window;
    (void)_surface;
    (void)_display;
    return NG_ERROR_PLATFORM_SPECIFIC;
}

int ng_platform_attach_menu(NGHandle _window, NGMenuHandle _menu) {
    (void)_window;
    (void)_menu;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_add_menu_item(NGMenuHandle _menu, const char* _title, unsigned int _id) {
    (void)_menu;
    (void)_title;
    (void)_id;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_add_menu_separator(NGMenuHandle _menu) {
    (void)_menu;
    return NG_ERROR_UNSUPPORTED;
}

NGMenuHandle ng_platform_create_submenu(NGMenuHandle _parentMenu, const char* _title) {
    (void)_parentMenu;
    (void)_title;
    return NULL;
}

int ng_platform_run(void) {
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_poll_events(void) {
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_wait_events(long long timeout_us) {
    (void)timeout_us;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_set_window_content(NGHandle window, NGHandle content) {
    extern int ng_android_set_window_content(NGHandle window, NGHandle content);
    return ng_android_set_window_content(window, content);
}

NGHandle ng_platform_create_button(const char* title, unsigned int id) {
    (void)id;
    return ng_android_create_button(title);
}

NGHandle ng_platform_create_label(const char* text) {
    return ng_android_create_label(text);
}

NGHandle ng_platform_create_box(int is_vertical) {
    (void)is_vertical;
    return NULL;
}

int ng_platform_element_set_change_id(NGHandle element, unsigned int id) {
    (void)element;
    (void)id;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_element_set_visible(NGHandle element, int visible) {
    (void)element;
    (void)visible;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_element_set_min_size(NGHandle element, int width, int height) {
    (void)element;
    (void)width;
    (void)height;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_element_set_accessible_name(NGHandle element, const char* name) {
    (void)element;
    (void)name;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_box_set_spacing(NGHandle box, int spacing) {
    (void)box;
    (void)spacing;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_box_set_padding(NGHandle box, int padding) {
    (void)box;
    (void)padding;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_element_set_enabled(NGHandle element, int enabled) {
    (void)element;
    (void)enabled;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_element_watch_destroy(NGHandle element, unsigned int id) {
    (void)element;
    (void)id;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_text_unit(void) {
    return NG_TEXT_UNIT_UTF16;
}

int ng_platform_text_get_selection(NGHandle text, int* start, int* end) {
    (void)text;
    (void)start;
    (void)end;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_text_set_selection(NGHandle text, int start, int end) {
    (void)text;
    (void)start;
    (void)end;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_text_replace(NGHandle text, int start, int end, const char* replacement) {
    (void)text;
    (void)start;
    (void)end;
    (void)replacement;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_text_undo(NGHandle text, int redo) {
    (void)text;
    (void)redo;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_text_can_undo(NGHandle text, int redo) {
    (void)text;
    (void)redo;
    return 0;
}

int ng_platform_text_set_feature(NGHandle text, int feature, int on) {
    (void)text;
    (void)feature;
    (void)on;
    return NG_ERROR_UNSUPPORTED;
}

NGHandle ng_platform_creation_parent(void) {
    return NULL;
}

int ng_platform_box_add(NGHandle box, NGHandle element, float weight) {
    (void)box;
    (void)element;
    (void)weight;
    return NG_ERROR_UNSUPPORTED;
}

NGHandle ng_platform_create_text_editor(void) {
    return NULL;
}

NGHandle ng_platform_create_text_view(int _is_editable) {
    (void)_is_editable;
    return NULL;
}

int ng_platform_set_text_content(NGHandle _text_handle, const char* _content) {
    (void)_text_handle;
    (void)_content;
    return NG_ERROR_UNSUPPORTED;
}

char* ng_platform_get_text_content(NGHandle _text_handle) {
    (void)_text_handle;
    return NULL;
}

void ng_platform_free_text_content(char* content) {
    if (content) {
        free(content);
    }
}

NGHandle ng_platform_create_canvas(int width, int height) {
    return ng_android_create_canvas(width, height);
}

void ng_platform_canvas_invalidate(NGHandle _canvas) {
    (void)_canvas;
}

float ng_platform_get_scale_factor(NGHandle window) {
    return ng_android_get_scale_factor(window);
}

int ng_platform_window_set_scale_override(NGHandle window, float scale) {
    (void)window;
    (void)scale;
    return 0;
}

void ng_platform_window_set_scale_factor_callback(NGHandle window, ScaleFactorCallback callback) {
    ng_android_window_set_scale_factor_callback(window, callback);
}

void ng_platform_window_set_lifecycle_callback(NGHandle window) {
    ng_android_window_set_lifecycle_callback(window);
}

void ng_platform_window_set_title(NGHandle window, const char* title) {
    extern void ng_android_window_set_title(NGHandle window, const char* title);
    ng_android_window_set_title(window, title);
}

int ng_platform_window_set_min_size(NGHandle window, int width, int height) {
    (void)window;
    (void)width;
    (void)height;
    return NG_ERROR_UNSUPPORTED;
}

void ng_platform_window_set_size(NGHandle window, int width, int height) {
    extern void ng_android_window_set_size(NGHandle window, int width, int height);
    ng_android_window_set_size(window, width, height);
}

void ng_platform_window_get_size(NGHandle window, int* width, int* height) {
    extern void ng_android_window_get_size(NGHandle window, int* width, int* height);
    ng_android_window_get_size(window, width, height);
}

void ng_platform_window_request_close(NGHandle window) {
    extern void ng_android_window_request_close(NGHandle window);
    ng_android_window_request_close(window);
}

int ng_platform_window_is_focused(NGHandle window) {
    extern int ng_android_window_is_focused(NGHandle window);
    return ng_android_window_is_focused(window);
}

int ng_platform_window_set_cursor_visible(NGHandle window, int visible) {
    (void)window;
    (void)visible;
    return NG_ERROR_PLATFORM_SPECIFIC;
}

int ng_platform_window_set_cursor_grab(NGHandle window, int mode) {
    (void)window;
    (void)mode;
    return NG_ERROR_PLATFORM_SPECIFIC;
}

int ng_platform_window_set_cursor_icon(NGHandle window, int icon) {
    (void)window;
    (void)icon;
    return NG_ERROR_PLATFORM_SPECIFIC;
}

int ng_platform_window_set_password_input(NGHandle window, int mode) {
    (void)window;
    (void)mode;
    return NG_SUCCESS;
}

unsigned int ng_platform_keyboard_state(void) {
    return 0;
}

int ng_platform_window_set_ime_allowed(NGHandle window, int allowed) {
    (void)window;
    (void)allowed;
    return NG_SUCCESS;
}

int ng_platform_window_end_ime_composition(NGHandle window) {
    (void)window;
    return NG_SUCCESS;
}

int ng_platform_window_set_ime_text(NGHandle window, const char* text, int length, int start, int end) {
    (void)window;
    (void)text;
    (void)length;
    (void)start;
    (void)end;
    return NG_SUCCESS;
}

int ng_platform_window_set_ime_cursor_area(NGHandle window, float x, float y, float width, float height) {
    (void)window;
    (void)x;
    (void)y;
    (void)width;
    (void)height;
    return NG_ERROR_PLATFORM_SPECIFIC;
}

int ng_platform_window_set_shortcuts(NGHandle window, const unsigned int* keycodes, const unsigned int* modifiers, int count) {
    (void)window;
    (void)keycodes;
    (void)modifiers;
    (void)count;
    return NG_ERROR_PLATFORM_SPECIFIC;
}

NGHandle ng_platform_create_image_view(void) {
    return NULL;
}

int ng_platform_image_view_load_from_path(NGHandle _v, const char* _path) {
    (void)_v;
    (void)_path;
    return NG_ERROR_PLATFORM_SPECIFIC;
}

int ng_platform_image_view_load_from_data(NGHandle _v, const unsigned char* _d, unsigned int _s) {
    (void)_v;
    (void)_d;
    (void)_s;
    return NG_ERROR_PLATFORM_SPECIFIC;
}

void ng_platform_image_view_set_scaling(NGHandle _v, int _mode) {
    (void)_v;
    (void)_mode;
}

int ng_platform_image_view_get_size(NGHandle _v, unsigned int* _w, unsigned int* _h) {
    (void)_v;
    (void)_w;
    (void)_h;
    return NG_ERROR_UNSUPPORTED;
}

void ng_platform_image_view_invalidate(NGHandle _v) {
    (void)_v;
}

NGHandle ng_platform_create_slider(double _min, double _max) {
    (void)_min;
    (void)_max;
    return NULL;
}

int ng_platform_slider_set_value(NGHandle _s, double _v) {
    (void)_s;
    (void)_v;
    return NG_ERROR_UNSUPPORTED;
}

double ng_platform_slider_get_value(NGHandle _s) {
    (void)_s;
    return 0.0;
}

int ng_platform_slider_set_enabled(NGHandle _s, int _e) {
    (void)_s;
    (void)_e;
    return NG_ERROR_UNSUPPORTED;
}

void ng_platform_slider_invalidate(NGHandle _s) {
    (void)_s;
}

NGHandle ng_platform_create_radio(const char* _label, NGHandle _previous) {
    (void)_label;
    (void)_previous;
    return NULL;
}

NGHandle ng_platform_create_spin_box(double _min, double _max, double _step, double _value) {
    (void)_min;
    (void)_max;
    (void)_step;
    (void)_value;
    return NULL;
}

double ng_platform_spin_box_get_value(NGHandle _s) {
    (void)_s;
    return 0.0;
}

int ng_platform_spin_box_set_value(NGHandle _s, double _v) {
    (void)_s;
    (void)_v;
    return NG_ERROR_UNSUPPORTED;
}

NGHandle ng_platform_create_search_field(void) {
    return NULL;
}

int ng_platform_text_set_placeholder(NGHandle _h, const char* _text) {
    (void)_h;
    (void)_text;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_element_set_tooltip(NGHandle _e, const char* _text) {
    (void)_e;
    (void)_text;
    return NG_SUCCESS;
}

NGHandle ng_platform_create_checkbox(const char* _label) {
    (void)_label;
    return NULL;
}

int ng_platform_checkbox_set_checked(NGHandle _c, int _v) {
    (void)_c;
    (void)_v;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_checkbox_get_checked(NGHandle _c) {
    (void)_c;
    return 0;
}

int ng_platform_checkbox_set_enabled(NGHandle _c, int _e) {
    (void)_c;
    (void)_e;
    return NG_ERROR_UNSUPPORTED;
}

void ng_platform_checkbox_invalidate(NGHandle _c) {
    (void)_c;
}

NGHandle ng_platform_create_progress_bar(void) {
    return NULL;
}

int ng_platform_progress_bar_set_value(NGHandle _p, double _v) {
    (void)_p;
    (void)_v;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_progress_bar_set_indeterminate(NGHandle _p, int _i) {
    (void)_p;
    (void)_i;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_progress_bar_set_enabled(NGHandle _p, int _e) {
    (void)_p;
    (void)_e;
    return NG_ERROR_UNSUPPORTED;
}

void ng_platform_progress_bar_invalidate(NGHandle _p) {
    (void)_p;
}

NGHandle ng_platform_create_combo_box(void) {
    return NULL;
}

int ng_platform_combo_box_add_item(NGHandle _c, const char* _item) {
    (void)_c;
    (void)_item;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_combo_box_set_selected(NGHandle _c, int _i) {
    (void)_c;
    (void)_i;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_combo_box_get_selected(NGHandle _c) {
    (void)_c;
    return -1;
}

int ng_platform_combo_box_clear(NGHandle _c) {
    (void)_c;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_combo_box_set_enabled(NGHandle _c, int _e) {
    (void)_c;
    (void)_e;
    return NG_ERROR_UNSUPPORTED;
}

void ng_platform_combo_box_invalidate(NGHandle _c) {
    (void)_c;
}

NGHandle ng_platform_create_tab_bar(unsigned int _id) {
    (void)_id;
    return NULL;
}

int ng_platform_tab_bar_add_tab(NGHandle _t, const char* _title) {
    (void)_t;
    (void)_title;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_tab_bar_remove_tab(NGHandle _t, int _i) {
    (void)_t;
    (void)_i;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_tab_bar_set_selected(NGHandle _t, int _i) {
    (void)_t;
    (void)_i;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_tab_bar_get_selected(NGHandle _t) {
    (void)_t;
    return -1;
}

void ng_platform_tab_bar_invalidate(NGHandle _t) {
    (void)_t;
}

NGHandle ng_platform_create_sidebar_list(unsigned int _id) {
    (void)_id;
    return NULL;
}

int ng_platform_sidebar_list_add_section(NGHandle _s, const char* _title) {
    (void)_s;
    (void)_title;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_sidebar_list_add_item(NGHandle _s, const char* _title, int _indent) {
    (void)_s;
    (void)_title;
    (void)_indent;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_sidebar_list_set_selected(NGHandle _s, int _i) {
    (void)_s;
    (void)_i;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_sidebar_list_get_selected(NGHandle _s) {
    (void)_s;
    return -1;
}

int ng_platform_sidebar_list_clear(NGHandle _s) {
    (void)_s;
    return NG_ERROR_UNSUPPORTED;
}

void ng_platform_sidebar_list_invalidate(NGHandle _s) {
    (void)_s;
}

NGHandle ng_platform_create_table(unsigned int id) {
    (void)id;
    return NULL;
}

int ng_platform_table_add_column(NGHandle table, const char* title) {
    (void)table;
    (void)title;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_table_insert_row(NGHandle table, int index, const char* const* cells, int count) {
    (void)table;
    (void)index;
    (void)cells;
    (void)count;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_table_set_row(NGHandle table, int index, const char* const* cells, int count) {
    (void)table;
    (void)index;
    (void)cells;
    (void)count;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_table_remove_row(NGHandle table, int index) {
    (void)table;
    (void)index;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_table_clear(NGHandle table) {
    (void)table;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_table_set_selected(NGHandle table, int index) {
    (void)table;
    (void)index;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_table_get_selected(NGHandle table) {
    (void)table;
    return -1;
}

NGHandle ng_platform_create_row_list(unsigned int id) {
    (void)id;
    return NULL;
}

int ng_platform_row_list_insert(NGHandle list, int index, NGHandle row) {
    (void)list;
    (void)index;
    (void)row;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_row_list_remove(NGHandle list, int index) {
    (void)list;
    (void)index;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_row_list_clear(NGHandle list) {
    (void)list;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_row_list_set_selected(NGHandle list, int index) {
    (void)list;
    (void)index;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_row_list_get_selected(NGHandle list) {
    (void)list;
    return -1;
}

NGHandle ng_platform_create_swiftui_host(int _w, int _h) {
    (void)_w;
    (void)_h;
    return NULL;
}

int ng_platform_add_menu_check_item(NGMenuHandle m, const char* t, unsigned int id, int c, int r) {
    (void)m; (void)t; (void)id; (void)c; (void)r;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_menu_item_set_enabled(NGMenuHandle m, unsigned int id, int e) {
    (void)m; (void)id; (void)e;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_menu_item_set_checked(NGMenuHandle m, unsigned int id, int c) {
    (void)m; (void)id; (void)c;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_window_set_menu_bar_visible(NGHandle window, int visible) {
    (void)window; (void)visible;
    return 0;
}

int ng_platform_window_menu_bar_visible(NGHandle window) {
    (void)window;
    return 1;
}

int ng_platform_menu_set_submenu_title(NGMenuHandle parent, NGMenuHandle submenu, const char* title) {
    (void)parent; (void)submenu; (void)title;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_menu_item_set_title(NGMenuHandle m, unsigned int id, const char* t) {
    (void)m; (void)id; (void)t;
    return NG_ERROR_UNSUPPORTED;
}

/* Android has no native menu bar, so no icon or badge is shown. */
int ng_platform_menu_item_set_icon(NGMenuHandle m, unsigned int id, unsigned int w, unsigned int h, const unsigned char* rgba) {
    (void)m; (void)id; (void)w; (void)h; (void)rgba;
    return NG_SUCCESS;
}

int ng_platform_menu_item_set_badge(NGMenuHandle m, unsigned int id, const char* t) {
    (void)m; (void)id; (void)t;
    return NG_SUCCESS;
}

int ng_platform_menu_item_remove(NGMenuHandle m, unsigned int id) {
    (void)m; (void)id;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_menu_move_last(NGMenuHandle m, unsigned int index) {
    (void)m;
    (void)index;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_menu_clear(NGMenuHandle m) {
    (void)m;
    return NG_ERROR_UNSUPPORTED;
}

char* ng_platform_file_dialog(NGHandle window, int kind, const char* title, const char* filters, const char* default_name, const char* directory, int multiple) {
    (void)window; (void)kind; (void)title; (void)filters;
    (void)default_name; (void)directory; (void)multiple;
    return NULL;
}

void ng_platform_free_dialog_paths(char* paths) {
    free(paths);
}

int ng_platform_message_box(NGHandle window, int kind, const char* title, const char* text, int buttons) {
    (void)window; (void)kind; (void)title; (void)text; (void)buttons;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_color_dialog(NGHandle window, const char* title, unsigned int argb_in, int alpha, unsigned int* argb_out) {
    (void)window; (void)title; (void)argb_in; (void)alpha; (void)argb_out;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_window_set_cursor_rgba(NGHandle window, const unsigned char* rgba, unsigned int width, unsigned int height, unsigned int hot_x, unsigned int hot_y) {
    (void)window; (void)rgba; (void)width; (void)height; (void)hot_x; (void)hot_y;
    return NG_ERROR_UNSUPPORTED;
}

void* ng_platform_canvas_acquire_buffer(NGHandle canvas, unsigned int width, unsigned int height, unsigned int* stride_px, unsigned int* buffer_index) {
    (void)canvas; (void)width; (void)height; (void)stride_px; (void)buffer_index;
    return NULL;
}

void ng_platform_canvas_present(NGHandle canvas) {
    (void)canvas;
}

void ng_platform_destroy_element(NGHandle element) {
    (void)element;
}

void ng_platform_frame_idle(void) {
}
