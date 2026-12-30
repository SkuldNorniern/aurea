#import "window.h"
#import "common/errors.h"
#import <Cocoa/Cocoa.h>

/* y grows downward from the top of the first screen, as in the window placement calls. */
static void ng_macos_rect_out(NSRect rect, CGFloat top, int* out) {
    out[0] = (int)rect.origin.x;
    out[1] = (int)(top - (rect.origin.y + rect.size.height));
    out[2] = (int)rect.size.width;
    out[3] = (int)rect.size.height;
}

/* What the screens look like now, as text to compare: the frames and scales, and the visible
   frames apart, since those change as the menu bar and the Dock hide for a full screen window. */
static NSArray<NSString*>* ng_macos_screens_snapshot(void) {
    NSMutableString* f = [NSMutableString string];
    NSMutableString* v = [NSMutableString string];
    for (NSScreen* screen in [NSScreen screens]) {
        [f appendFormat:@"%@ %g;", NSStringFromRect([screen frame]), (double)[screen backingScaleFactor]];
        [v appendFormat:@"%@;", NSStringFromRect([screen visibleFrame])];
    }
    return @[f, v];
}

static NSString* g_screen_frames;
static NSString* g_screen_visible;

/* Tells every window when screens come, go or are rearranged, or their work area changes on its own.
   The work area changing for a full screen window is not told; it comes back when that ends. */
void ng_macos_observe_screens(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        NSArray<NSString*>* first = ng_macos_screens_snapshot();
        g_screen_frames = first[0];
        g_screen_visible = first[1];
        [[NSNotificationCenter defaultCenter]
            addObserverForName:NSApplicationDidChangeScreenParametersNotification
                        object:nil
                         queue:[NSOperationQueue mainQueue]
                    usingBlock:^(NSNotification* note) {
                        (void)note;
                        NSArray<NSString*>* now = ng_macos_screens_snapshot();
                        NSString* frames = now[0];
                        NSString* visible = now[1];
                        BOOL moved = ![frames isEqualToString:g_screen_frames];
                        BOOL resized = ![visible isEqualToString:g_screen_visible] && !ng_macos_fullscreen_busy();
                        if (!moved && !resized) return;
                        g_screen_frames = frames;
                        g_screen_visible = visible;
                        ng_macos_send_monitors_changed();
                    }];
    });
}

int ng_macos_screen_refresh(NSScreen* screen) {
    if (@available(macOS 12.0, *)) return (int)[screen maximumFramesPerSecond] * 1000;
    return 0;
}

int ng_macos_monitor_count(void) {
    ng_macos_observe_screens();
    return (int)[[NSScreen screens] count];
}

int ng_macos_monitor_get(int index, int* rects, float* scale, int* millihertz, char* name, int name_cap) {
    ng_macos_observe_screens();
    NSArray<NSScreen*>* screens = [NSScreen screens];
    if (index < 0 || (NSUInteger)index >= [screens count] || !rects || !scale || !millihertz) {
        return NG_ERROR_INVALID_PARAMETER;
    }
    NSScreen* screen = [screens objectAtIndex:(NSUInteger)index];
    CGFloat top = [[screens objectAtIndex:0] frame].size.height;
    ng_macos_rect_out([screen frame], top, rects);
    ng_macos_rect_out([screen visibleFrame], top, rects + 4);
    *scale = (float)[screen backingScaleFactor];
    *millihertz = ng_macos_screen_refresh(screen);
    if (name && name_cap > 0) {
        name[0] = 0;
        if (@available(macOS 10.15, *)) {
            const char* text = [[screen localizedName] UTF8String];
            if (text) strlcpy(name, text, (size_t)name_cap);
        }
    }
    /* the first screen holds the menu bar */
    return index == 0 ? 1 : 0;
}
