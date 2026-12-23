/* A window whose title bar the app draws, and what a title bar does to its window. */
#import "chrome.h"
#import "common/errors.h"
#import <Cocoa/Cocoa.h>

/* The content goes under the bar, which turns clear; the traffic lights stay on top of it. */
int ng_macos_window_set_title_bar(NGHandle window, int custom) {
    if (!window) return NG_ERROR_INVALID_HANDLE;
    NSWindow* nsWindow = (__bridge NSWindow*)window;
    NSRect frame = [nsWindow frame];
    NSWindowStyleMask style = [nsWindow styleMask];
    [nsWindow setStyleMask:custom ? style | NSWindowStyleMaskFullSizeContentView
                                  : style & ~NSWindowStyleMaskFullSizeContentView];
    [nsWindow setTitlebarAppearsTransparent:custom != 0];
    [nsWindow setTitleVisibility:custom ? NSWindowTitleHidden : NSWindowTitleVisible];
    [nsWindow setFrame:frame display:YES];
    return NG_SUCCESS;
}

/* A drag starts from a mouse down; the app may ask a frame after its own. */
static void start_move(NSWindow* window) {
    NSEvent* press = [NSEvent mouseEventWithType:NSEventTypeLeftMouseDown
                                        location:[window mouseLocationOutsideOfEventStream]
                                   modifierFlags:0
                                       timestamp:[[NSProcessInfo processInfo] systemUptime]
                                    windowNumber:[window windowNumber]
                                         context:nil
                                     eventNumber:0
                                      clickCount:1
                                        pressure:1.0f];
    if (press) [window performWindowDragWithEvent:press];
}

int ng_macos_window_command(NGHandle window, int command) {
    if (!window) return NG_ERROR_INVALID_HANDLE;
    NSWindow* nsWindow = (__bridge NSWindow*)window;
    BOOL full = ([nsWindow styleMask] & NSWindowStyleMaskFullScreen) != 0;
    switch (command) {
        case NG_WINDOW_MOVE:
            if (!full) start_move(nsWindow);
            return NG_SUCCESS;
        case NG_WINDOW_MINIMIZE:
            [nsWindow miniaturize:nil];
            return NG_SUCCESS;
        case NG_WINDOW_MAXIMIZE:
        case NG_WINDOW_RESTORE:
            if (!full && [nsWindow isZoomed] != (command == NG_WINDOW_MAXIMIZE)) [nsWindow zoom:nil];
            return NG_SUCCESS;
        case NG_WINDOW_MENU:
            return NG_ERROR_UNSUPPORTED;
        default:
            return NG_ERROR_INVALID_PARAMETER;
    }
}
