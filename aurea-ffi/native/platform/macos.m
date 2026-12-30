#import "macos.h"
#import "macos/window.h"
#import "macos/keyboard.h"
#import "macos/menu.h"
#import "common/errors.h"
#import "common/rust_callbacks.h"
#import "macos/elements.h"
#import "macos/utils.h"

#import <Cocoa/Cocoa.h>
#import <CoreFoundation/CoreFoundation.h>
#import <CoreVideo/CoreVideo.h>
#import <QuartzCore/QuartzCore.h>
#import <stdatomic.h>
static BOOL app_initialized = FALSE;
static BOOL s_in_nsapp_run = NO;

/* the quit held for the app's answer, and why it came */
static BOOL s_quit_waiting = NO;
static int s_quit_reason = 0;
/* the app said quit: the terminate its last window closing sends asks nothing again */
static BOOL s_quitting = NO;
/* held in the app's own loop: AppKit was told cancel, so that loop keeps its turns, and a session
   end answered yes is asked of AppKit again, this time let through */
static BOOL s_quit_held_here = NO;
static BOOL s_session_quit = NO;

#define NG_FOURCC(a, b, c, d) (((OSType)(a) << 24) | ((OSType)(b) << 16) | ((OSType)(c) << 8) | (OSType)(d))

/* why the quit Apple event came, as ng_invoke_quit_request takes it; 0 the person */
static int ng_macos_quit_reason(void) {
    NSAppleEventDescriptor* event = [[NSAppleEventManager sharedAppleEventManager] currentAppleEvent];
    if (!event || [event eventClass] != NG_FOURCC('a', 'e', 'v', 't') ||
        [event eventID] != NG_FOURCC('q', 'u', 'i', 't')) {
        return 0;
    }
    NSAppleEventDescriptor* why = [event attributeDescriptorForKeyword:NG_FOURCC('w', 'h', 'y', '?')];
    OSType code = [why enumCodeValue] ? [why enumCodeValue] : [why typeCodeValue];
    if (code == NG_FOURCC('r', 'l', 'g', 'o')) return 1;
    if (code == NG_FOURCC('r', 'e', 's', 't')) return 2;
    if (code == NG_FOURCC('s', 'h', 'u', 't')) return 3;
    if (code == NG_FOURCC('q', 'u', 'i', 'a')) return 4;
    return 0;
}

/* ends [NSApp run], so Window::run returns */
static void ng_macos_stop_run(NSApplication* app) {
    [app stop:nil];
    NSEvent* nudge = [NSEvent otherEventWithType:NSEventTypeApplicationDefined
                                        location:NSZeroPoint
                                   modifierFlags:0
                                       timestamp:0
                                    windowNumber:0
                                         context:nil
                                         subtype:0
                                           data1:0
                                           data2:0];
    [app postEvent:nudge atStart:NO];
}

/* the app said quit and its windows are closing: a session end goes on, a person's quit ends run */
static NSApplicationTerminateReply ng_macos_quit_now(NSApplication* app, int reason) {
    if (reason != 0) return NSTerminateNow;
    s_quitting = YES;
    if (s_in_nsapp_run) ng_macos_stop_run(app);
    return NSTerminateCancel;
}

void ng_macos_quit_answered(int quit) {
    if (!s_quit_waiting) return;
    s_quit_waiting = NO;
    if (s_quit_held_here) {
        s_quit_held_here = NO;
        /* a person's quit is done: the windows closed with the answer */
        if (quit && s_quit_reason != 0) {
            s_session_quit = YES;
            [NSApp terminate:nil];
        }
        return;
    }
    if (quit && s_quit_reason != 0) {
        [NSApp replyToApplicationShouldTerminate:YES];
        return;
    }
    [NSApp replyToApplicationShouldTerminate:NO];
    if (!quit) return;
    s_quitting = YES;
    if (s_in_nsapp_run) ng_macos_stop_run(NSApp);
}

@interface AppDelegate : NSObject <NSApplicationDelegate>
@end

@implementation AppDelegate
- (void)application:(NSApplication *)sender openFiles:(NSArray<NSString *> *)paths {
    for (NSString* path in paths) ng_invoke_file_opened(path.fileSystemRepresentation);
    [sender replyToOpenOrPrint:NSApplicationDelegateReplySuccess];
}

- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)sender {
    (void)sender;
    return s_in_nsapp_run && ng_macos_hide_on_close_count == 0;
}

- (NSApplicationTerminateReply)applicationShouldTerminate:(NSApplication *)sender {
    if (s_quit_waiting) return NSTerminateCancel;
    if (s_session_quit) return NSTerminateNow;
    if (s_quitting) return ng_macos_quit_now(sender, 0);
    int reason = ng_macos_quit_reason();
    switch (ng_invoke_quit_request(reason)) {
        case 0: return ng_macos_quit_now(sender, reason);
        case 1: return NSTerminateCancel;
        case 2:
            s_quit_waiting = YES;
            s_quit_reason = reason;
            /* NSTerminateLater runs AppKit's own loop until the answer; the app's loop would stall */
            if (!s_in_nsapp_run) {
                s_quit_held_here = YES;
                return NSTerminateCancel;
            }
            return NSTerminateLater;
        default: break;
    }
    /* no quit hook: each window is asked as its close button would be */
    if (!s_in_nsapp_run) return ng_macos_request_close_all() > 0 ? NSTerminateCancel : NSTerminateNow;
    /* under run one that keeps itself keeps the app */
    if (ng_macos_close_all() > 0) return NSTerminateCancel;
    ng_macos_stop_run(sender);
    return NSTerminateCancel;
}
@end

static AppDelegate* app_delegate = nil;

API_AVAILABLE(macos(14.0))
@interface NgDisplayLinkProxy : NSObject
@end

API_AVAILABLE(macos(14.0))
@implementation NgDisplayLinkProxy
- (void)onDisplayLink:(CADisplayLink*)link {
    (void)link;
    ng_process_frames();
}
@end

static CADisplayLink* s_display_link API_AVAILABLE(macos(14.0)) = nil;
static __weak NSScreen* s_display_link_screen = nil;
static NgDisplayLinkProxy* s_display_link_proxy API_AVAILABLE(macos(14.0)) = nil;

#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"

static CVDisplayLinkRef s_cv_display_link = NULL;
static atomic_bool s_cv_frame_queued = false;
static volatile BOOL s_cv_link_running = NO;
static BOOL s_using_legacy = NO;

static CVReturn legacy_display_link_callback(
    CVDisplayLinkRef link,
    const CVTimeStamp* now,
    const CVTimeStamp* output,
    CVOptionFlags flagsIn,
    CVOptionFlags* flagsOut,
    void* ctx)
{
    (void)link;
    (void)now;
    (void)output;
    (void)flagsIn;
    (void)flagsOut;
    (void)ctx;
    if (atomic_exchange(&s_cv_frame_queued, true)) return kCVReturnSuccess;
    dispatch_async(dispatch_get_main_queue(), ^{
        atomic_store(&s_cv_frame_queued, false);
        ng_process_frames();
    });
    return kCVReturnSuccess;
}

static void legacy_display_link_init(void) {
    s_using_legacy = YES;
    CVDisplayLinkCreateWithActiveCGDisplays(&s_cv_display_link);
    if (s_cv_display_link) {
        CVDisplayLinkSetOutputCallback(s_cv_display_link, legacy_display_link_callback, NULL);
    }
}

static void legacy_display_link_cleanup(void) {
    if (s_cv_display_link) {
        if (s_cv_link_running) {
            CVDisplayLinkStop(s_cv_display_link);
            s_cv_link_running = NO;
        }
        CVDisplayLinkRelease(s_cv_display_link);
        s_cv_display_link = NULL;
    }
}

static void legacy_display_link_follow(NSScreen* screen) {
    NSNumber* display = screen.deviceDescription[@"NSScreenNumber"];
    if (s_cv_display_link && display) {
        CVDisplayLinkSetCurrentCGDisplay(s_cv_display_link, display.unsignedIntValue);
    }
}

static void legacy_display_link_request_frame(void) {
    if (s_cv_display_link && !s_cv_link_running) {
        CVDisplayLinkStart(s_cv_display_link);
        s_cv_link_running = YES;
    }
}

static void legacy_display_link_frame_idle(void) {
    if (s_cv_display_link && s_cv_link_running) {
        CVDisplayLinkStop(s_cv_display_link);
        s_cv_link_running = NO;
    }
}
#pragma clang diagnostic pop

void ng_macos_display_link_follow(NSScreen* screen) {
    if (!screen || screen == s_display_link_screen) return;
    s_display_link_screen = screen;
    if (s_using_legacy) {
        legacy_display_link_follow(screen);
    } else if (@available(macOS 14.0, *)) {
        if (!s_display_link_proxy) return;
        BOOL paused = s_display_link ? s_display_link.paused : YES;
        [s_display_link invalidate];
        s_display_link = [screen displayLinkWithTarget:s_display_link_proxy selector:@selector(onDisplayLink:)];
        s_display_link.paused = paused;
        [s_display_link addToRunLoop:[NSRunLoop mainRunLoop] forMode:NSRunLoopCommonModes];
    }
}

static dispatch_source_t s_memory_pressure = nil;

/* Warn and critical pressure only; normal means it has eased. */
static void ng_macos_watch_memory(void) {
    s_memory_pressure = dispatch_source_create(
        DISPATCH_SOURCE_TYPE_MEMORYPRESSURE, 0,
        DISPATCH_MEMORYPRESSURE_WARN | DISPATCH_MEMORYPRESSURE_CRITICAL, dispatch_get_main_queue());
    if (!s_memory_pressure) return;
    dispatch_source_set_event_handler(s_memory_pressure, ^{
        ng_macos_send_memory_warning();
    });
    dispatch_resume(s_memory_pressure);
}

int ng_macos_init(void) {
    if (!app_initialized) {
        [NSApplication sharedApplication];
        /* only Finder, `open` and Dock drops reach openFiles:, not the program's own arguments */
        [[NSUserDefaults standardUserDefaults]
            registerDefaults:@{@"NSTreatUnknownArgumentsAsOpen" : @"NO"}];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
        [NSEvent setMouseCoalescingEnabled:NO];

        app_delegate = [[AppDelegate alloc] init];
        [NSApp setDelegate:app_delegate];
        ng_macos_menu_bar_install();
        ng_macos_watch_appearance();
        ng_macos_watch_keyboard();
        ng_macos_watch_memory();

        [NSApp finishLaunching];
        ng_macos_activate();

        if (@available(macOS 14.0, *)) {
            s_display_link_proxy = [[NgDisplayLinkProxy alloc] init];
            NSScreen* screen = [NSScreen mainScreen];
            if (screen) {
                s_display_link = [screen displayLinkWithTarget:s_display_link_proxy
                                                        selector:@selector(onDisplayLink:)];
                s_display_link.paused = YES;
                [s_display_link addToRunLoop:[NSRunLoop mainRunLoop] forMode:NSRunLoopCommonModes];
            } else {
                legacy_display_link_init();
            }
        } else {
            legacy_display_link_init();
        }

        app_initialized = TRUE;
    }
    return NG_SUCCESS;
}

void ng_macos_cleanup(void) {
    if (app_initialized) {
        if (s_memory_pressure) {
            dispatch_source_cancel(s_memory_pressure);
            s_memory_pressure = nil;
        }
        if (s_using_legacy) {
            legacy_display_link_cleanup();
        } else if (@available(macOS 14.0, *)) {
            if (s_display_link) {
                [s_display_link invalidate];
                s_display_link = nil;
            }
            s_display_link_proxy = nil;
        }
        app_initialized = FALSE;
    }
}

static atomic_int s_waiting = 0;
static const short AUREA_WAKE_SUBTYPE = 0x4157;

static void ng_macos_wake_wait(void) {
    if (!atomic_exchange(&s_waiting, 0)) return;
    NSEvent* wake = [NSEvent otherEventWithType:NSEventTypeApplicationDefined
                                       location:NSZeroPoint
                                  modifierFlags:0
                                      timestamp:0
                                   windowNumber:0
                                        context:nil
                                        subtype:AUREA_WAKE_SUBTYPE
                                          data1:0
                                          data2:0];
    [NSApp postEvent:wake atStart:NO];
}
static void request_frame_on_main(void) {
    if (s_using_legacy) {
        legacy_display_link_request_frame();
    } else if (@available(macOS 14.0, *)) {
        if (s_display_link) {
            s_display_link.paused = NO;
        }
    }
}

void ng_macos_request_frame(void) {
    ng_macos_wake_wait();
    if ([NSThread isMainThread]) {
        request_frame_on_main();
    } else {
        dispatch_async(dispatch_get_main_queue(), ^{
            request_frame_on_main();
        });
    }
}

void ng_macos_frame_idle(void) {
    if (s_using_legacy) {
        legacy_display_link_frame_idle();
    } else if (@available(macOS 14.0, *)) {
        if (s_display_link) {
            s_display_link.paused = YES;
        }
    }
}

int ng_macos_run(void) {
    /* a run started again after a quit asks again */
    s_quitting = NO;
    s_in_nsapp_run = YES;
    [NSApp run];
    s_in_nsapp_run = NO;
    return NG_SUCCESS;
}

int ng_macos_poll_events(void) {
    @autoreleasepool {
        CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.001, true);
        CFAbsoluteTime until = CFAbsoluteTimeGetCurrent() + 0.002;
        for (int handled = 0; handled < 64 && CFAbsoluteTimeGetCurrent() < until; handled++) {
            NSEvent* event = [NSApp nextEventMatchingMask:NSEventMaskAny
                                              untilDate:[NSDate distantPast]
                                                 inMode:NSDefaultRunLoopMode
                                                dequeue:YES];
            if (event == nil) {
                event = [NSApp nextEventMatchingMask:NSEventMaskAny
                                          untilDate:[NSDate distantPast]
                                             inMode:NSEventTrackingRunLoopMode
                                            dequeue:YES];
            }
            if (event == nil) {
                break;
            }
            [NSApp sendEvent:event];
        }
        [NSApp updateWindows];
    }
    return NG_SUCCESS;
}

int ng_macos_wait_events(long long timeout_us) {
    if (timeout_us == 0) return ng_macos_poll_events();
    @autoreleasepool {
        NSDate* until = timeout_us < 0
            ? [NSDate distantFuture]
            : [NSDate dateWithTimeIntervalSinceNow:(double)timeout_us / 1e6];
        atomic_store(&s_waiting, 1);
        NSEvent* event = [NSApp nextEventMatchingMask:NSEventMaskAny
                                            untilDate:until
                                               inMode:NSDefaultRunLoopMode
                                              dequeue:YES];
        atomic_store(&s_waiting, 0);
        BOOL wake = event && event.type == NSEventTypeApplicationDefined
            && event.subtype == AUREA_WAKE_SUBTYPE;
        if (event && !wake) [NSApp sendEvent:event];
    }
    return ng_macos_poll_events();
}
