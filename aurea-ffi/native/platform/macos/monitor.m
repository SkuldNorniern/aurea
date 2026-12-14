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

/* Tells every window when screens come, go or are rearranged. */
void ng_macos_observe_screens(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        [[NSNotificationCenter defaultCenter]
            addObserverForName:NSApplicationDidChangeScreenParametersNotification
                        object:nil
                         queue:[NSOperationQueue mainQueue]
                    usingBlock:^(NSNotification* note) {
                        (void)note;
                        ng_macos_send_monitors_changed();
                    }];
    });
}

int ng_macos_monitor_count(void) {
    ng_macos_observe_screens();
    return (int)[[NSScreen screens] count];
}

int ng_macos_monitor_get(int index, int* rects, float* scale, char* name, int name_cap) {
    ng_macos_observe_screens();
    NSArray<NSScreen*>* screens = [NSScreen screens];
    if (index < 0 || (NSUInteger)index >= [screens count] || !rects || !scale) {
        return NG_ERROR_INVALID_PARAMETER;
    }
    NSScreen* screen = [screens objectAtIndex:(NSUInteger)index];
    CGFloat top = [[screens objectAtIndex:0] frame].size.height;
    ng_macos_rect_out([screen frame], top, rects);
    ng_macos_rect_out([screen visibleFrame], top, rects + 4);
    *scale = (float)[screen backingScaleFactor];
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
