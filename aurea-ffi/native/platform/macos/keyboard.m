#import "keyboard.h"
#import "content_view.h"
#import "common/errors.h"
#import "common/input.h"
#import "common/rust_callbacks.h"
#import <Carbon/Carbon.h>

unsigned int ng_macos_keyboard_state(void) {
    unsigned int state = 0;
    if ([NSEvent modifierFlags] & NSEventModifierFlagCapsLock) state |= NG_KEYBOARD_CAPS_LOCK;
    TISInputSourceRef source = TISCopyCurrentKeyboardInputSource();
    if (source) {
        CFBooleanRef latin = (CFBooleanRef)TISGetInputSourceProperty(
            source, kTISPropertyInputSourceIsASCIICapable);
        if (latin && !CFBooleanGetValue(latin)) state |= NG_KEYBOARD_NON_LATIN;
        CFRelease(source);
    }
    return state;
}

static AureaContentView* ng_macos_content(NSWindow* window) {
    NSView* view = [window contentView];
    return [view isKindOfClass:[AureaContentView class]] ? (AureaContentView*)view : nil;
}

void ng_macos_secure_input_update(void) {
    /* the system counts the calls, so one flag keeps them in pairs */
    static BOOL secure = NO;
    BOOL wanted = [NSApp isActive] &&
                  ng_macos_content([NSApp keyWindow]).passwordInput != NG_PASSWORD_NONE;
    if (wanted == secure) return;
    if ((wanted ? EnableSecureEventInput() : DisableSecureEventInput()) == noErr) secure = wanted;
}

/* A context of its own lets only Latin input sources in, as NSSecureTextField does. The person's
   own source comes back when another context takes over. */
static void ng_macos_latin_only(AureaContentView* content, BOOL only) {
    if (only == (content.latinContext != nil)) return;
    if (only) {
        NSTextInputContext* context = [[NSTextInputContext alloc] initWithClient:(id<NSTextInputClient>)content];
        context.allowedInputSourceLocales = @[ NSAllRomanInputSourcesLocaleIdentifier ];
        content.latinContext = context;
    } else {
        [content.latinContext deactivate];
        content.latinContext = nil;
    }
    if (content.window.isKeyWindow) [[content inputContext] activate];
}

int ng_macos_window_set_password_input(NGHandle window, int mode) {
    if (!window) return NG_ERROR_INVALID_HANDLE;
    AureaContentView* content = ng_macos_content((__bridge NSWindow*)window);
    if (!content) return NG_ERROR_PLATFORM_SPECIFIC;
    if (content.passwordInput == mode) return NG_SUCCESS;
    content.passwordInput = mode;
    ng_macos_latin_only(content, mode == NG_PASSWORD_LATIN);
    ng_macos_secure_input_update();
    return NG_SUCCESS;
}

void ng_macos_watch_keyboard(void) {
    [[NSDistributedNotificationCenter defaultCenter]
        addObserverForName:(__bridge NSString*)kTISNotifySelectedKeyboardInputSourceChanged
                    object:nil
                     queue:[NSOperationQueue mainQueue]
                usingBlock:^(NSNotification* note) {
                    (void)note;
                    ng_invoke_keyboard_changed();
                }];
    for (NSNotificationName name in @[
             NSApplicationDidBecomeActiveNotification, NSApplicationDidResignActiveNotification
         ]) {
        [[NSNotificationCenter defaultCenter] addObserverForName:name
                                                          object:nil
                                                           queue:nil
                                                      usingBlock:^(NSNotification* note) {
                                                          (void)note;
                                                          ng_macos_secure_input_update();
                                                      }];
    }
}
