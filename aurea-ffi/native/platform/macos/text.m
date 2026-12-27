#import "text.h"
#import "ime.h"
#import "content_view.h"
#import "common/rust_callbacks.h"

/* The view as a text client: what the input method makes goes to the app as TextInput, what it
   is composing as ImePreedit. */
@interface AureaContentView (Text) <NSTextInputClient>
- (void)commitMarkedText:(NSEvent*)event;
- (void)dropMarkedText;
- (BOOL)interpretKey:(NSEvent*)event;
- (void)endRun:(BOOL)type;
- (void)typeText:(NSString*)text;
- (BOOL)holdsText;
@end

@implementation AureaContentView (Text)

/* A press commits what an input method is composing, before the press goes out.
   input method sees the press first like in a text view, it commits by itself.
   if it keeps the text, put ours in. either way it drops its copy, so it cant come twice. */
- (void)commitMarkedText:(NSEvent*)event {
    BOOL held = heldText != nil;
    [self endRun:YES];
    if (![self hasMarkedText]) {
        /* a held syllable was never marked, but the input method still has it */
        if (held) [[self inputContext] discardMarkedText];
        return;
    }
    [[self inputContext] handleEvent:event];
    if ([self hasMarkedText]) {
        NSString* text = markedText;
        [self insertText:text replacementRange:NSMakeRange(NSNotFound, 0)];
    }
    [[self inputContext] discardMarkedText];
}

/* on focus loss the Rust side types the composition in itself; drop ours and the input
   method's, so it cant come twice and keyDown doesnt hold keys back after focus comes back */
- (void)dropMarkedText {
    BOOL held = heldText != nil;
    [self endRun:NO];
    if (![self hasMarkedText]) {
        if (held) [[self inputContext] discardMarkedText];
        return;
    }
    markedText = nil;
    [[self inputContext] discardMarkedText];
}

/* no context while the input method is kept out, so nothing composes. The one of a password only
   limits the input sources: interpretKey: still types the key's own characters */
- (NSTextInputContext*)inputContext {
    if (self.latinContext) return self.latinContext;
    return self.imeBlocked ? nil : [super inputContext];
}

/* interpretKeyEvents ends in insertText, setMarkedText or doCommandBySelector. Without a
   context it types nothing, so a kept-out input method types the key's own characters. */
- (BOOL)interpretKey:(NSEvent*)event {
    imeSentCommand = NO;
    if (self.imeBlocked) {
        NSEventModifierFlags held =
            event.modifierFlags & (NSEventModifierFlagCommand | NSEventModifierFlagControl);
        NSString* chars = event.characters;
        if (!held && chars.length > 0) {
            [self insertText:chars replacementRange:NSMakeRange(NSNotFound, 0)];
        }
        return NO;
    }
    [self interpretKeyEvents:@[event]];
    /* a key sent on can move the caret, so the run ends with the held text typed in first */
    if (imeSentCommand) [self endRun:YES];
    return imeSentCommand;
}

/* Ends the typed run. The held text goes in as typed, or on a drop is left to the Rust side,
   which types a composition in itself on focus loss. */
- (void)endRun:(BOOL)type {
    NSString* held = heldText;
    heldText = nil;
    typedRun = nil;
    if (!held) return;
    ng_macos_ime_preedit(self, nil, NSMakeRange(NSNotFound, 0));
    if (type) [self typeText:held];
}

static NSUInteger ng_macos_chars(NSString* text) {
    return [text lengthOfBytesUsingEncoding:NSUTF32StringEncoding] / 4;
}

static BOOL ng_macos_is_hangul(NSString* text) {
    if (text.length != 1) return NO;
    unichar c = [text characterAtIndex:0];
    return (c >= 0x1100 && c <= 0x11FF) || (c >= 0x3131 && c <= 0x318E) ||
           (c >= 0xAC00 && c <= 0xD7A3);
}

/* The input method retypes the end of what it typed, as the accent popup does with a held key: the
   app selects it, and the text typed next replaces it. */
- (void)replaceTyped:(NSRange)range {
    if (!self.windowHandle) return;
    NSUInteger chars = ng_macos_chars([typedRun substringFromIndex:range.location]);
    ng_invoke_ime_select(self.windowHandle, -(int)chars, 0, 0);
    [typedRun deleteCharactersInRange:range];
}

/* Text the input method typed without composing. A Hangul letter is held, since the next key
   may retype it in place; anything else, or a retype of what is already typed, goes in. */
- (void)takeTypedText:(NSString*)text replacementRange:(NSRange)range {
    if (!typedRun) typedRun = [NSMutableString string];
    NSUInteger heldAt = typedRun.length - heldText.length;
    BOOL retype = heldText && range.location == heldAt && range.length == heldText.length;
    if (retype) {
        [typedRun deleteCharactersInRange:range];
        heldText = nil;
    } else if (heldText) {
        NSString* held = heldText;
        heldText = nil;
        ng_macos_ime_preedit(self, nil, NSMakeRange(NSNotFound, 0));
        [self typeText:held];
    } else if (range.location < typedRun.length && NSMaxRange(range) == typedRun.length) {
        [self replaceTyped:range];
    }
    [typedRun appendString:text];
    if (ng_macos_is_hangul(text)) {
        heldText = [text copy];
        ng_macos_ime_preedit(self, heldText, NSMakeRange(heldText.length, 0));
        return;
    }
    if (retype) ng_macos_ime_preedit(self, nil, NSMakeRange(NSNotFound, 0));
    [self typeText:text];
    /* only the last syllable is ever retyped, so a long run need not be kept */
    if (typedRun.length > 256) typedRun = nil;
}

- (void)insertText:(id)string replacementRange:(NSRange)replacementRange {
    NSString* text = [string isKindOfClass:[NSAttributedString class]] ? [string string] : string;
    if ([self hasMarkedText]) {
        markedText = nil;
        ng_macos_ime_preedit(self, nil, NSMakeRange(NSNotFound, 0));
    } else if (!self.imeBlocked && text) {
        [self takeTypedText:text replacementRange:replacementRange];
        return;
    }
    [self typeText:text];
}

- (void)typeText:(NSString*)text {
    if (!self.windowHandle || !text || [text length] == 0) return;

    unichar first = [text characterAtIndex:0];
    BOOL isControl = (first < 0x0020 || first == 0x007F);
    BOOL isFnKeyChar = (first >= 0xF700 && first <= 0xF8FF);
    if (isControl || isFnKeyChar) return;

    const char* utf8 = [text UTF8String];
    if (utf8) {
        ng_invoke_text_input(self.windowHandle, utf8);
    }
}

- (void)setMarkedText:(id)string selectedRange:(NSRange)selectedRange replacementRange:(NSRange)replacementRange {
    (void)replacementRange;
    NSString* text = [string isKindOfClass:[NSAttributedString class]] ? [string string] : string;
    [self endRun:YES];
    markedText = (text && [text length] > 0) ? [text copy] : nil;
    ng_macos_ime_preedit(self, markedText, selectedRange);
}

- (void)unmarkText {
    if (![self hasMarkedText]) return;
    markedText = nil;
    ng_macos_ime_preedit(self, nil, NSMakeRange(NSNotFound, 0));
}

- (BOOL)hasMarkedText {
    return markedText != nil && [markedText length] > 0;
}

- (BOOL)holdsText {
    return heldText != nil;
}

- (NSRange)markedRange {
    return [self hasMarkedText] ? NSMakeRange(0, [markedText length]) : NSMakeRange(NSNotFound, 0);
}

/* an input method that finds no caret may type its first key bare instead of composing it, so
   the caret is at the end of what is composing, or of the typed run */
- (NSRange)selectedRange {
    if (self.imeBlocked) return NSMakeRange(NSNotFound, 0);
    if ([self hasMarkedText]) return NSMakeRange([markedText length], 0);
    return NSMakeRange(typedRun.length, 0);
}

- (NSArray<NSAttributedStringKey>*)validAttributesForMarkedText {
    return @[];
}

/* the typed run is the whole document the input method sees, it reads back what to retype */
- (NSAttributedString*)attributedSubstringForProposedRange:(NSRange)range actualRange:(NSRangePointer)actualRange {
    if (!typedRun || range.location >= typedRun.length) return nil;
    NSRange part = NSIntersectionRange(range, NSMakeRange(0, typedRun.length));
    if (actualRange) *actualRange = part;
    return [[NSAttributedString alloc] initWithString:[typedRun substringWithRange:part]];
}

- (NSAttributedString*)attributedString {
    return [[NSAttributedString alloc] initWithString:typedRun ?: @""];
}

- (NSUInteger)characterIndexForPoint:(NSPoint)point {
    (void)point;
    return NSNotFound;
}

- (NSRect)firstRectForCharacterRange:(NSRange)range actualRange:(NSRangePointer)actualRange {
    (void)range;
    (void)actualRange;
    CGFloat h = [self bounds].size.height;
    NSRect local = NSMakeRect(
        self.imeArea.origin.x,
        h - self.imeArea.origin.y - self.imeArea.size.height,
        self.imeArea.size.width,
        self.imeArea.size.height);
    NSRect inWindow = [self convertRect:local toView:nil];
    return [self window] ? [[self window] convertRectToScreen:inWindow] : inWindow;
}

- (void)doCommandBySelector:(SEL)selector {
    /* deleting the held letter takes it back, as in a composition, the app never had it */
    if (heldText && selector == @selector(deleteBackward:)) {
        NSUInteger held = heldText.length;
        [typedRun deleteCharactersInRange:NSMakeRange(typedRun.length - held, held)];
        heldText = nil;
        ng_macos_ime_preedit(self, nil, NSMakeRange(NSNotFound, 0));
        return;
    }
    imeSentCommand = YES;
}

@end

BOOL ng_macos_text_composing(AureaContentView* view) {
    return [view hasMarkedText] || [view holdsText];
}

BOOL ng_macos_text_key(AureaContentView* view, NSEvent* event) {
    return [view interpretKey:event];
}

void ng_macos_text_commit(AureaContentView* view, NSEvent* event) {
    [view commitMarkedText:event];
}

void ng_macos_text_drop(AureaContentView* view) {
    [view dropMarkedText];
}
