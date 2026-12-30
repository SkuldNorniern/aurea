#import "ios/ios.h"
#include <stdlib.h>
#import "ios/window.h"
#import "ios/elements.h"
#import "ios/host.h"
#import "ios/text.h"
#import "../common/errors.h"
#import "../common/clipboard.h"
#import "../common/clipboard_type.h"
#import <UIKit/UIKit.h>
#import <objc/runtime.h>
void ng_ios_notify_destroyed(UIView* view);

static char kBoxWeightKey;
#include <math.h>
#include <string.h>

int ng_platform_wheel_lines(void) {
    return 3;
}

void ng_platform_double_click(unsigned int* ms, float* distance) {
    *ms = 500;
    *distance = 4.0f;
}

int ng_platform_prefers_dark(void) {
    if (@available(iOS 13.0, *)) {
        switch (UIScreen.mainScreen.traitCollection.userInterfaceStyle) {
            case UIUserInterfaceStyleDark: return 1;
            case UIUserInterfaceStyleLight: return 0;
            default: return -1;
        }
    }
    return 0;
}

int ng_platform_reduced_motion(void) {
    return UIAccessibilityIsReduceMotionEnabled() ? 1 : 0;
}

int ng_platform_locales(char* buf, int cap) {
    int need = 0;
    for (NSString* tag in [NSLocale preferredLanguages]) {
        need += (int)strlen(tag.UTF8String) + 1;
    }
    if (buf && need > 0 && cap >= need) {
        char* at = buf;
        for (NSString* tag in [NSLocale preferredLanguages]) {
            size_t n = strlen(tag.UTF8String) + 1;
            memcpy(at, tag.UTF8String, n);
            at += n;
        }
    }
    return need;
}

int ng_platform_init(void) {
    return ng_ios_init();
}

void ng_platform_cleanup(void) {
    ng_ios_cleanup();
}

NGHandle ng_platform_create_window(const char* title, int width, int height) {
    return ng_ios_create_window(title, width, height);
}

void ng_platform_destroy_window(NGHandle handle) {
    ng_ios_destroy_window(handle);
}

NGMenuHandle ng_platform_create_menu(void) {
    return ng_ios_create_menu();
}

void ng_platform_destroy_menu(NGMenuHandle handle) {
    ng_ios_destroy_menu(handle);
}

int ng_platform_attach_menu(NGHandle _window, NGMenuHandle _menu) {
    (void)_window;
    return ng_ios_attach_menu(_menu);
}

int ng_platform_add_menu_item(NGMenuHandle _menu, const char* _title, unsigned int _id) {
    return ng_ios_add_menu_item(_menu, _title, _id);
}

NGMenuHandle ng_platform_create_submenu(NGMenuHandle _parentMenu, const char* _title) {
    return ng_ios_create_submenu(_parentMenu, _title);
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
    return ng_ios_set_window_content(window, content);
}

NGHandle ng_platform_create_button(const char* title, unsigned int id) {
    return ng_ios_create_button(title, id);
}

NGHandle ng_platform_create_label(const char* text) {
    return ng_ios_create_label(text);
}

NGHandle ng_platform_create_box(int is_vertical) {
    return ng_ios_create_box(is_vertical);
}

int ng_platform_box_add(NGHandle box, NGHandle element, float weight) {
    int result = ng_ios_box_add(box, element);
    /* Weighted children share the room left over by weight, each sized against the first. */
    if (result == NG_SUCCESS && weight > 0) {
        UIStackView* stack = (__bridge UIStackView*)box;
        UIView* view = (__bridge UIView*)element;
        UILayoutConstraintAxis axis = stack.axis;
        [view setContentHuggingPriority:UILayoutPriorityDefaultLow - 1 forAxis:axis];
        [view setContentCompressionResistancePriority:UILayoutPriorityDefaultLow - 1 forAxis:axis];
        objc_setAssociatedObject(view, &kBoxWeightKey, @(weight), OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        UIView* lead = nil;
        for (UIView* other in stack.arrangedSubviews) {
            if (objc_getAssociatedObject(other, &kBoxWeightKey)) {
                lead = other;
                break;
            }
        }
        if (lead && lead != view) {
            float first = [objc_getAssociatedObject(lead, &kBoxWeightKey) floatValue];
            BOOL vertical = axis == UILayoutConstraintAxisVertical;
            NSLayoutDimension* mine = vertical ? view.heightAnchor : view.widthAnchor;
            NSLayoutDimension* theirs = vertical ? lead.heightAnchor : lead.widthAnchor;
            NSLayoutConstraint* share = [mine constraintEqualToAnchor:theirs multiplier:weight / first];
            share.priority = UILayoutPriorityDefaultHigh;
            share.active = YES;
        }
    }
    return result;
}

void ng_platform_free_text_content(char* content) {
    if (content) {
        free(content);
    }
}

NGHandle ng_platform_create_canvas(int width, int height) {
    return ng_ios_create_canvas(width, height);
}

void ng_platform_canvas_invalidate(NGHandle canvas) {
    if (canvas) [(__bridge UIView*)canvas setNeedsDisplay];
}

void ng_platform_canvas_invalidate_rect(NGHandle canvas, float x, float y, float width, float height) {
    if (canvas) [(__bridge UIView*)canvas setNeedsDisplayInRect:CGRectMake(x, y, width, height)];
}

void ng_platform_canvas_update_buffer(NGHandle canvas, const unsigned char* buffer, unsigned int size, unsigned int width, unsigned int height) {
    (void)canvas; (void)buffer; (void)size; (void)width; (void)height;
}

void* ng_platform_canvas_acquire_buffer(NGHandle canvas, unsigned int width, unsigned int height, unsigned int* stride_px, unsigned int* buffer_index) {
    (void)canvas; (void)width; (void)height; (void)stride_px; (void)buffer_index;
    return NULL;
}

void ng_platform_canvas_present(NGHandle canvas) {
    (void)canvas;
}

void ng_platform_canvas_get_size(NGHandle canvas, unsigned int* width, unsigned int* height) {
    CGSize size = canvas ? ((__bridge UIView*)canvas).bounds.size : CGSizeZero;
    if (width) *width = (unsigned int)size.width;
    if (height) *height = (unsigned int)size.height;
}

void ng_platform_canvas_get_pixel_size(NGHandle canvas, unsigned int* width, unsigned int* height) {
    UIView* view = (__bridge UIView*)canvas;
    CGFloat scale = view ? view.contentScaleFactor : 1.0;
    CGSize size = view ? view.bounds.size : CGSizeZero;
    if (width) *width = (unsigned int)lround(size.width * scale);
    if (height) *height = (unsigned int)lround(size.height * scale);
}

NGHandle ng_platform_canvas_get_window(NGHandle canvas) {
    return canvas ? (__bridge NGHandle)((__bridge UIView*)canvas).window : NULL;
}

NGHandle ng_platform_create_image_view(void) {
    return ng_ios_create_image_view();
}

int ng_platform_image_view_load_from_path(NGHandle image_view, const char* path) {
    return ng_ios_image_view_load_from_path(image_view, path);
}

int ng_platform_image_view_load_from_data(NGHandle image_view, const unsigned char* data, unsigned int size) {
    return ng_ios_image_view_load_from_data(image_view, data, size);
}

void ng_platform_image_view_set_scaling(NGHandle image_view, int scaling_mode) {
    ng_ios_image_view_set_scaling(image_view, scaling_mode);
}

int ng_platform_image_view_get_size(NGHandle image_view, unsigned int* width, unsigned int* height) {
    if (!image_view || !width || !height) return NG_ERROR_INVALID_PARAMETER;
    UIImage* image = ((__bridge UIImageView*)image_view).image;
    if (!image) return NG_ERROR_INVALID_HANDLE;
    *width = (unsigned int)(image.size.width * image.scale);
    *height = (unsigned int)(image.size.height * image.scale);
    return NG_SUCCESS;
}

NGHandle ng_platform_create_slider(double min, double max) {
    return ng_ios_create_slider(min, max);
}

int ng_platform_slider_set_value(NGHandle slider, double value) {
    return ng_ios_slider_set_value(slider, value);
}

double ng_platform_slider_get_value(NGHandle slider) {
    return ng_ios_slider_get_value(slider);
}

int ng_platform_slider_set_enabled(NGHandle slider, int enabled) {
    return ng_ios_slider_set_enabled(slider, enabled);
}

NGHandle ng_platform_create_checkbox(const char* label) {
    return ng_ios_create_checkbox(label);
}

int ng_platform_checkbox_set_checked(NGHandle checkbox, int checked) {
    return ng_ios_checkbox_set_checked(checkbox, checked);
}

int ng_platform_checkbox_get_checked(NGHandle checkbox) {
    return ng_ios_checkbox_get_checked(checkbox);
}

int ng_platform_checkbox_set_enabled(NGHandle checkbox, int enabled) {
    return ng_ios_checkbox_set_enabled(checkbox, enabled);
}

NGHandle ng_platform_create_progress_bar(void) {
    return ng_ios_create_progress_bar();
}

int ng_platform_progress_bar_set_value(NGHandle progress_bar, double value) {
    return ng_ios_progress_bar_set_value(progress_bar, value);
}

int ng_platform_progress_bar_set_indeterminate(NGHandle progress_bar, int indeterminate) {
    return ng_ios_progress_bar_set_indeterminate(progress_bar, indeterminate);
}

int ng_platform_progress_bar_set_enabled(NGHandle progress_bar, int enabled) {
    return ng_ios_progress_bar_set_enabled(progress_bar, enabled);
}

NGHandle ng_platform_create_combo_box(void) {
    return ng_ios_create_combo_box();
}

int ng_platform_combo_box_add_item(NGHandle combo_box, const char* item) {
    return ng_ios_combo_box_add_item(combo_box, item);
}

int ng_platform_combo_box_set_selected(NGHandle combo_box, int index) {
    return ng_ios_combo_box_set_selected(combo_box, index);
}

int ng_platform_combo_box_get_selected(NGHandle combo_box) {
    return ng_ios_combo_box_get_selected(combo_box);
}

int ng_platform_combo_box_clear(NGHandle combo_box) {
    return ng_ios_combo_box_clear(combo_box);
}

int ng_platform_combo_box_set_enabled(NGHandle combo_box, int enabled) {
    return ng_ios_combo_box_set_enabled(combo_box, enabled);
}

float ng_platform_get_scale_factor(NGHandle window) {
    return ng_ios_get_scale_factor(window);
}

int ng_platform_window_set_scale_override(NGHandle window, float scale) {
    (void)window;
    (void)scale;
    return 0;
}

void ng_platform_window_set_scale_factor_callback(NGHandle window, ScaleFactorCallback callback) {
    ng_ios_window_set_scale_factor_callback(window, callback);
}

void ng_platform_window_set_lifecycle_callback(NGHandle window) {
    ng_ios_window_set_lifecycle_callback(window);
}

void ng_platform_window_set_title(NGHandle window, const char* title) {
    ng_ios_window_set_title(window, title);
}

int ng_platform_window_set_min_size(NGHandle window, int width, int height) {
    (void)window;
    (void)width;
    (void)height;
    return NG_ERROR_UNSUPPORTED;
}

/* iOS has no frame to place, no taskbar and no beep; platform_dispatch.c is not built here, so
   these answer what it answers for a system without the call. */

void ng_platform_beep(void) {}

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

NGHandle ng_platform_create_sheet(NGHandle parent, const char* title, int width, int height) {
    (void)parent;
    (void)title;
    (void)width;
    (void)height;
    return NULL;
}

int ng_platform_window_get_placement(NGHandle window, int* rect) {
    (void)window;
    (void)rect;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_window_set_placement(NGHandle window, const int* rect, int maximized) {
    (void)window;
    (void)rect;
    (void)maximized;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_window_set_fullscreen(NGHandle window, int on, int monitor) {
    (void)window;
    (void)on;
    (void)monitor;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_window_is_fullscreen(NGHandle window) {
    (void)window;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_window_set_title_bar(NGHandle window, int custom) {
    (void)window;
    (void)custom;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_window_command(NGHandle window, int command) {
    (void)window;
    (void)command;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_window_set_maximize_area(NGHandle window, const float* rect) {
    (void)window;
    (void)rect;
    return NG_SUCCESS;
}

NGHandle ng_platform_window_under_pointer(double* x, double* y) {
    (void)x;
    (void)y;
    return NULL;
}

int ng_platform_window_move_to_monitor(NGHandle window, int monitor) {
    (void)window;
    (void)monitor;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_window_monitor(NGHandle window) {
    (void)window;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_monitor_count(void) {
    return 0;
}

int ng_platform_monitor_get(int index, int* rects, float* scale, int* millihertz, char* name, int name_cap) {
    (void)index;
    (void)rects;
    (void)scale;
    (void)millihertz;
    (void)name;
    (void)name_cap;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_window_request_attention(NGHandle window, int critical) {
    (void)window;
    (void)critical;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_window_refresh_rate(NGHandle window) {
    (void)window;
    return (int)lroundf(ng_ios_refresh_rate() * 1000.0f);
}

int ng_platform_window_end_ime_composition(NGHandle window) {
    (void)window;
    ng_ios_text_drop();
    return NG_SUCCESS;
}

int ng_platform_window_await_configure(NGHandle window, unsigned int timeout_ms) {
    (void)window;
    (void)timeout_ms;
    return 1;
}

void ng_platform_window_set_size(NGHandle window, int width, int height) {
    ng_ios_window_set_size(window, width, height);
}

void ng_platform_window_get_size(NGHandle window, int* width, int* height) {
    ng_ios_window_get_size(window, width, height);
}

void ng_platform_window_request_close(NGHandle window) {
    ng_ios_window_request_close(window);
}

void ng_platform_window_set_close_guard(NGHandle window, int guarded) {
    (void)window;
    (void)guarded;
}

int ng_platform_window_is_focused(NGHandle window) {
    return ng_ios_window_is_focused(window);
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


int ng_platform_add_menu_check_item(NGMenuHandle m, const char* t, unsigned int id, int c, int r) {
    (void)r;
    return ng_ios_add_menu_check_item(m, t, id, c);
}

int ng_platform_menu_item_set_enabled(NGMenuHandle m, unsigned int id, int e) {
    return ng_ios_menu_item_set_enabled(m, id, e);
}

int ng_platform_menu_item_set_checked(NGMenuHandle m, unsigned int id, int c) {
    return ng_ios_menu_item_set_checked(m, id, c);
}

int ng_platform_window_set_menu_bar_visible(NGHandle window, int visible) {
    (void)window;
    (void)visible;
    return 0;
}

int ng_platform_window_menu_bar_visible(NGHandle window) {
    (void)window;
    return 1;
}

int ng_platform_menu_set_submenu_title(NGMenuHandle parent, NGMenuHandle submenu, const char* title) {
    return ng_ios_menu_set_submenu_title(parent, submenu, title);
}

int ng_platform_menu_item_set_title(NGMenuHandle m, unsigned int id, const char* t) {
    return ng_ios_menu_item_set_title(m, id, t);
}

/* iOS menus show no icon or badge yet; the row is set without them. */
int ng_platform_menu_item_set_icon(NGMenuHandle m, unsigned int id, unsigned int w, unsigned int h, const unsigned char* rgba) {
    (void)m; (void)id; (void)w; (void)h; (void)rgba;
    return NG_SUCCESS;
}

int ng_platform_menu_item_set_badge(NGMenuHandle m, unsigned int id, const char* t) {
    (void)m; (void)id; (void)t;
    return NG_SUCCESS;
}

int ng_platform_menu_item_remove(NGMenuHandle m, unsigned int id) {
    return ng_ios_menu_item_remove(m, id);
}

int ng_platform_menu_move_last(NGMenuHandle m, unsigned int index) {
    return ng_ios_menu_move_last(m, index);
}

int ng_platform_menu_clear(NGMenuHandle m) {
    return ng_ios_menu_clear(m);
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

void ng_platform_destroy_element(NGHandle element) {
    if (!element) return;
    UIView* view = (__bridge_transfer UIView*)element;
    if (![view isKindOfClass:[UIView class]]) return;
    ng_ios_notify_destroyed(view);
    [view removeFromSuperview];
}

void ng_platform_frame_idle(void) {
}

void ng_platform_request_frame(void) {
}

NGHandle ng_platform_create_window_with_type(const char* title, int width, int height, int window_type) {
    (void)window_type;
    return ng_platform_create_window(title, width, height);
}

NGHandle ng_platform_window_get_content_view(NGHandle window) {
    if (!window) return NULL;
    return (__bridge NGHandle)((__bridge UIWindow*)window).rootViewController.view;
}

void ng_platform_window_show(NGHandle window) {
    if (window) ((__bridge UIWindow*)window).hidden = NO;
}

void ng_platform_window_focus(NGHandle window) {
    if (window) [(__bridge UIWindow*)window makeKeyWindow];
}

void ng_platform_window_hide(NGHandle window) {
    if (window) ((__bridge UIWindow*)window).hidden = YES;
}

int ng_platform_window_is_visible(NGHandle window) {
    return window && !((__bridge UIWindow*)window).hidden ? 1 : 0;
}

int ng_platform_window_occlusion(NGHandle window) {
    return ng_platform_window_is_visible(window) ? 0 : 2;
}

int ng_platform_window_set_hide_on_close(NGHandle window, int hide) {
    (void)window; (void)hide;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_window_set_icon_rgba(NGHandle window, const unsigned char* rgba, unsigned int width, unsigned int height) {
    (void)window; (void)rgba; (void)width; (void)height;
    return NG_ERROR_UNSUPPORTED;
}

void ng_platform_window_set_position(NGHandle window, int x, int y) {
    (void)window; (void)x; (void)y;
}

void ng_platform_window_get_position(NGHandle window, int* x, int* y) {
    (void)window;
    if (x) *x = 0;
    if (y) *y = 0;
}

int ng_platform_window_get_xcb_handle(NGHandle window, uint32_t* xcb_window, void** xcb_connection) {
    (void)window; (void)xcb_window; (void)xcb_connection;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_window_get_wayland_handle(NGHandle window, void** surface, void** display) {
    (void)window; (void)surface; (void)display;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_add_menu_separator(NGMenuHandle menu) {
    return ng_ios_add_menu_separator(menu);
}

void ng_platform_box_invalidate(NGHandle box) {
    if (box) [(__bridge UIView*)box setNeedsLayout];
}

void ng_platform_image_view_invalidate(NGHandle image_view) {
    if (image_view) [(__bridge UIView*)image_view setNeedsDisplay];
}

void ng_platform_slider_invalidate(NGHandle slider) {
    if (slider) [(__bridge UIView*)slider setNeedsDisplay];
}

void ng_platform_checkbox_invalidate(NGHandle checkbox) {
    if (checkbox) [(__bridge UIView*)checkbox setNeedsDisplay];
}

void ng_platform_combo_box_invalidate(NGHandle combo_box) {
    if (combo_box) [(__bridge UIView*)combo_box setNeedsDisplay];
}

int ng_platform_detach_element(NGHandle element) {
    if (!element) return NG_ERROR_INVALID_HANDLE;
    UIView* view = (__bridge UIView*)element;
    if (view.superview) {
        CFRetain(element);
        [view removeFromSuperview];
    }
    return NG_SUCCESS;
}

void ng_platform_element_released_to_parent(NGHandle element) {
    if (element) CFRelease(element);
}

void ng_platform_element_retain(NGHandle element) {
    if (element) CFRetain(element);
}

void ng_platform_element_release(NGHandle element) {
    if (element) CFRelease(element);
}

NGHandle ng_platform_creation_parent(void) {
    return NULL;
}

void ng_platform_canvas_set_gpu_owned(NGHandle canvas, int gpu_owned) {
    (void)canvas; (void)gpu_owned;
}

NGHandle ng_platform_canvas_get_native_handle(NGHandle canvas) {
    return canvas;
}

int ng_platform_canvas_get_xcb_handle(NGHandle canvas, uint32_t* xcb_window, void** xcb_connection) {
    (void)canvas; (void)xcb_window; (void)xcb_connection;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_canvas_get_wayland_handle(NGHandle canvas, void** surface, void** display) {
    (void)canvas; (void)surface; (void)display;
    return NG_ERROR_UNSUPPORTED;
}

int ng_platform_get_clipboard_text(char** text) {
    NSString* string = [UIPasteboard generalPasteboard].string;
    *text = string ? strdup(string.UTF8String) : NULL;
    return NG_SUCCESS;
}

void ng_platform_free_clipboard_text(char* text) {
    free(text);
}

int ng_platform_set_clipboard_text(const char* text) {
    if (!text) return NG_ERROR_INVALID_PARAMETER;
    [UIPasteboard generalPasteboard].string = [NSString stringWithUTF8String:text] ?: @"";
    return NG_SUCCESS;
}

/* Clipboard formats are MIME-style names mapped to UTIs (see clipboard_type.h), or the app's own
   type names. */
static NSString* ng_ios_pasteboard_type(const char* format) {
    return ng_clipboard_type(format, @"public.png");
}

int ng_platform_clipboard_formats(size_t max_bytes, unsigned char** data, size_t* len) {
    @autoreleasepool {
        int result = NG_SUCCESS;
        for (NSString* type in [UIPasteboard generalPasteboard].pasteboardTypes) {
            const char* name = [type isEqualToString:@"public.png"] ? "image/png" : type.UTF8String;
            if (name && (result = ng_clipboard_append(data, len, name, max_bytes))) break;
        }
        return result;
    }
}

int ng_platform_clipboard_read(const char* format, size_t max_bytes, unsigned char** data, size_t* len) {
    @autoreleasepool {
        if (!format) return NG_ERROR_INVALID_PARAMETER;
        NSString* type = ng_ios_pasteboard_type(format);
        if (!type) return NG_ERROR_INVALID_PARAMETER;
        UIPasteboard* clipboard = [UIPasteboard generalPasteboard];
        NSData* bytes = [clipboard dataForPasteboardType:type];
        /* A picture copied as JPEG or HEIC still pastes as PNG. */
        if (!bytes && !strcmp(format, "image/png") && clipboard.hasImages) {
            UIImage* image = clipboard.image;
            if (image) {
                CGImageRef pixels = image.CGImage;
                if (pixels && CGImageGetHeight(pixels) &&
                    CGImageGetWidth(pixels) > max_bytes / 4 / CGImageGetHeight(pixels)) {
                    return NG_ERROR_LIMIT_EXCEEDED;
                }
                bytes = UIImagePNGRepresentation(image);
            }
        }
        if (!bytes) return NG_SUCCESS;
        if (bytes.length > max_bytes) return NG_ERROR_LIMIT_EXCEEDED;
        unsigned char* copy = (unsigned char*)malloc(bytes.length ? bytes.length : 1);
        if (!copy) return NG_ERROR_PLATFORM_SPECIFIC;
        if (bytes.length) memcpy(copy, bytes.bytes, bytes.length);
        *data = copy;
        *len = bytes.length;
        return NG_SUCCESS;
    }
}

int ng_platform_clipboard_write(const NGClipboardEntry* entries, size_t count) {
    @autoreleasepool {
        UIPasteboard* clipboard = [UIPasteboard generalPasteboard];
        if (!count) {
            clipboard.items = @[];
            return NG_SUCCESS;
        }
        NSMutableDictionary<NSString*, id>* item = [NSMutableDictionary dictionary];
        for (size_t i = 0; i < count; ++i) {
            NSString* type = entries[i].format ? ng_ios_pasteboard_type(entries[i].format) : nil;
            if (!type || (entries[i].len && !entries[i].data) || item[type]) return NG_ERROR_INVALID_PARAMETER;
            item[type] = [NSData dataWithBytes:entries[i].data length:entries[i].len];
        }
        clipboard.items = @[ item ];
        return NG_SUCCESS;
    }
}

void ng_platform_clipboard_free(unsigned char* data) {
    free(data);
}
