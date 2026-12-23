#ifndef NATIVE_GUI_MACOS_UTILS_H
#define NATIVE_GUI_MACOS_UTILS_H

#include <stddef.h>

#ifdef __OBJC__
@class NSString;
@class NSBitmapImageRep;
@class NSView;
@class NSMenu;
#endif

#ifdef __cplusplus
extern "C" {
#endif

#ifdef __OBJC__
NSString* ng_macos_to_nsstring(const char* str);
NSBitmapImageRep* ng_macos_rgba_bitmap(const unsigned char* rgba, unsigned int width, unsigned int height);
int ng_macos_is_wrapping_label(NSView* view);
/* Puts the app's native font on a control or text view, or takes it off again; nothing for a view
   that has no font or a fixed-pitch one. The size it had before is kept, scaled to the app's. */
void ng_macos_style_view(NSView* view);
/* The same for a menu and the menus under it. */
void ng_macos_style_menu(NSMenu* menu);
#endif

int ng_macos_reduced_motion(void);
void ng_macos_double_click(unsigned int* ms, float* distance);
int ng_macos_prefers_dark(void);
void ng_macos_beep(void);
int ng_macos_set_native_font(const char* family, float size, int weight, int italic);
int ng_macos_add_native_font(const unsigned char* data, size_t len);
void ng_macos_activate(void);
void ng_macos_watch_appearance(void);
int ng_macos_locales(char* buf, int cap);

#ifdef __cplusplus
}
#endif

#endif