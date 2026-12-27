#ifndef NATIVE_GUI_MACOS_CONTENT_VIEW_H
#define NATIVE_GUI_MACOS_CONTENT_VIEW_H

#import <Cocoa/Cocoa.h>

/* The view every Aurea window holds. window.m has the shared part, the input feature files
   (pen, raw, gesture, drop, text, ime) take their events from it. */
@interface AureaContentView : NSView {
    NSTrackingArea* trackingArea;
    int buttonsHeld;
    BOOL exitHeld;
    unsigned int modifiersDown;
    NSString* markedText;
    /* Korean after an input source switch types each syllable and then retypes it in place;
       the run it typed so far, and its last character, still held as a preedit */
    NSMutableString* typedRun;
    NSString* heldText;
    BOOL imeSentCommand;
    NSMutableIndexSet* keysDown;
}
@property (nonatomic, assign) void* windowHandle;
@property (nonatomic, strong) NSCursor* cursor;
@property (nonatomic, assign) BOOL usesMetalLayer;
@property (nonatomic, assign) BOOL hidesCursor;
/* 0 free, 1 confined, 2 locked */
@property (nonatomic, assign) int grabMode;
/* the first raw delta after a lock is the warp to the middle, drop it */
@property (nonatomic, assign) BOOL rawSuppress;
/* the window's delegate: the window holds it only weakly, its view keeps it alive */
@property (nonatomic, strong) id<NSWindowDelegate> windowDelegate;
/* key codes of app shortcuts pressed in this window, so their release goes out too */
@property (nonatomic, strong) NSMutableIndexSet* heldShortcuts;
/* where the caret of the focused field is, for the candidate window. view points, top down */
@property (nonatomic, assign) NSRect imeArea;
/* the input method stays out: keys type as they are, with nothing composed */
@property (nonatomic, assign) BOOL imeBlocked;
/* NG_PASSWORD_*: whether a password field has the keyboard */
@property (nonatomic, assign) int passwordInput;
/* while a password field takes only Latin input sources */
@property (nonatomic, strong) NSTextInputContext* latinContext;
@end

/* NG_MOD_* of an event. */
unsigned int ng_macos_modifiers(NSEvent* event);
/* The modifiers of a mouse event, with NG_POINTER_PEN when a tablet moved it. */
unsigned int ng_macos_mouse_modifiers(NSEvent* event);
/* NG_KEY_* of a hardware key code. */
unsigned int ng_macos_keycode_from_event(unsigned short keycode);

#endif
