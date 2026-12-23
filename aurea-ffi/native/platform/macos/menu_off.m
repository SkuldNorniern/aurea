#import <Cocoa/Cocoa.h>
#import "menu.h"

/* Without menus there is no bar. Fullscreen keeps the system's Ctrl+Cmd+F. */
void ng_macos_menu_bar_install(void) {}

BOOL ng_macos_menu_key(NSEvent* event) {
    const NSEventModifierFlags held = NSEventModifierFlagCommand | NSEventModifierFlagControl;
    const NSEventModifierFlags all = held | NSEventModifierFlagOption | NSEventModifierFlagShift;
    if (([event modifierFlags] & all) != held) return NO;
    if (![[[event charactersIgnoringModifiers] lowercaseString] isEqualToString:@"f"]) return NO;
    [[event window] toggleFullScreen:nil];
    return YES;
}
