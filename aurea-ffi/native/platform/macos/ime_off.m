#import "ime.h"
#import "window.h"
#import "common/errors.h"

BOOL ng_macos_ime_built(void) {
    return NO;
}

/* Without IME a window has no input method, so nothing composes and keys type their own text. */
void ng_macos_ime_preedit(AureaContentView* view, NSString* text, NSRange selected) {
    (void)view;
    (void)text;
    (void)selected;
}

int ng_macos_window_set_ime_cursor_area(NGHandle window, float x, float y, float width, float height) {
    (void)window;
    (void)x;
    (void)y;
    (void)width;
    (void)height;
    return NG_SUCCESS;
}

int ng_macos_window_set_ime_allowed(NGHandle window, int allowed) {
    (void)window;
    (void)allowed;
    return NG_SUCCESS;
}

int ng_macos_window_end_ime_composition(NGHandle window) {
    (void)window;
    return NG_SUCCESS;
}
