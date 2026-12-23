#import "utils.h"
#import "../../common/errors.h"
#import "../../common/rust_callbacks.h"
#import <Cocoa/Cocoa.h>
#import <CoreText/CoreText.h>
#import <objc/runtime.h>
#include <string.h>
#include <limits.h>

NSString* ng_macos_to_nsstring(const char* str) {
    return str ? [NSString stringWithUTF8String:str] : nil;
}

NSBitmapImageRep* ng_macos_rgba_bitmap(const unsigned char* rgba, unsigned int width, unsigned int height) {
    if (!rgba || width == 0 || height == 0 || width > INT_MAX / 4 || height > INT_MAX) return nil;
    NSBitmapImageRep* bitmap = [[NSBitmapImageRep alloc]
        initWithBitmapDataPlanes:NULL
                      pixelsWide:(NSInteger)width
                      pixelsHigh:(NSInteger)height
                   bitsPerSample:8
                 samplesPerPixel:4
                        hasAlpha:YES
                        isPlanar:NO
                  colorSpaceName:NSDeviceRGBColorSpace
                    bitmapFormat:NSBitmapFormatAlphaNonpremultiplied
                     bytesPerRow:(NSInteger)width * 4
                    bitsPerPixel:32];
    if (!bitmap || !bitmap.bitmapData) return nil;
    memcpy(bitmap.bitmapData, rgba, (size_t)width * height * 4);
    return [bitmap bitmapImageRepByRetaggingWithColorSpace:[NSColorSpace sRGBColorSpace]] ?: bitmap;
}

/* The app's native font, from ng_platform_set_native_font. */
static struct {
    BOOL active;
    NSString* family; /* empty keeps the system's face */
    CGFloat size;     /* 0 keeps the system's size */
    int weight;       /* CSS */
    BOOL italic;
} g_native;

/* What a view's font was before the app's went on, and the font that went on: when the view's font
   is another, the app set its own since, and that one is the new start. */
@interface NGFontBase : NSObject
@property (nonatomic, strong) NSFont* assigned;
@property (nonatomic) CGFloat size;
@property (nonatomic) BOOL strong;
@end
@implementation NGFontBase
@end

static const char kFontBaseKey = 0;

static NSFontWeight ng_macos_font_weight(int css) {
    if (css < 150) return NSFontWeightUltraLight;
    if (css < 250) return NSFontWeightThin;
    if (css < 350) return NSFontWeightLight;
    if (css < 450) return NSFontWeightRegular;
    if (css < 550) return NSFontWeightMedium;
    if (css < 650) return NSFontWeightSemibold;
    if (css < 750) return NSFontWeightBold;
    if (css < 850) return NSFontWeightHeavy;
    return NSFontWeightBlack;
}

/* The app's font at `size`, the system's face when it names none. */
static NSFont* ng_macos_app_font(CGFloat size, BOOL strong) {
    int css = strong && g_native.weight < 600 ? 600 : g_native.weight;
    NSFontWeight weight = ng_macos_font_weight(css);
    NSFont* font = nil;
    if (g_native.family.length) {
        NSDictionary* traits = @{
            NSFontWeightTrait: @(weight),
            NSFontSymbolicTrait: @(g_native.italic ? NSFontItalicTrait : 0),
        };
        NSFontDescriptor* descriptor = [NSFontDescriptor fontDescriptorWithFontAttributes:@{
            NSFontFamilyAttribute: g_native.family,
            NSFontTraitsAttribute: traits,
        }];
        font = [NSFont fontWithDescriptor:descriptor size:size];
    }
    if (!font) {
        font = [NSFont systemFontOfSize:size weight:weight];
        if (g_native.italic) {
            font = [[NSFontManager sharedFontManager] convertFont:font toHaveTrait:NSItalicFontMask] ?: font;
        }
    }
    return font;
}

void ng_macos_style_view(NSView* view) {
    NSFont* current = nil;
    if ([view isKindOfClass:[NSTextView class]]) current = [(NSTextView*)view font];
    else if ([view isKindOfClass:[NSControl class]]) current = [(NSControl*)view font];
    if (!current) return;
    NGFontBase* base = objc_getAssociatedObject(view, &kFontBaseKey);
    /* a fixed pitch font is the control's own, unless it is the one we put on it */
    if (current.isFixedPitch && !(base && base.assigned == current)) return;
    if (!base || base.assigned != current) {
        if (!g_native.active) return;
        base = [[NGFontBase alloc] init];
        base.size = current.pointSize;
        base.strong = [[NSFontManager sharedFontManager] weightOfFont:current] >= 8;
    }
    NSFont* next;
    if (g_native.active) {
        CGFloat size = g_native.size > 0 ? g_native.size * base.size / [NSFont systemFontSize] : base.size;
        next = ng_macos_app_font(size, base.strong);
    } else {
        next = base.strong ? [NSFont systemFontOfSize:base.size weight:NSFontWeightSemibold]
                           : [NSFont systemFontOfSize:base.size];
    }
    if ([view isKindOfClass:[NSTextView class]]) [(NSTextView*)view setFont:next];
    else [(NSControl*)view setFont:next];
    base.assigned = next;
    [view invalidateIntrinsicContentSize];
    [view.superview setNeedsLayout:YES];
    objc_setAssociatedObject(view, &kFontBaseKey, g_native.active ? base : nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
}

void ng_macos_style_menu(NSMenu* menu) {
    if (!menu) return;
    NSFont* system = [NSFont menuFontOfSize:0];
    menu.font = g_native.active ? ng_macos_app_font(g_native.size > 0 ? g_native.size : system.pointSize, NO) : system;
    for (NSMenuItem* item in menu.itemArray) ng_macos_style_menu(item.submenu);
}

static void ng_macos_style_tree(NSView* view) {
    ng_macos_style_view(view);
    for (NSView* child in view.subviews) ng_macos_style_tree(child);
}

int ng_macos_add_native_font(const unsigned char* data, size_t len) {
    @autoreleasepool {
        CGDataProviderRef provider = CGDataProviderCreateWithData(NULL, data, len, NULL);
        CGFontRef font = provider ? CGFontCreateWithDataProvider(provider) : NULL;
        CGDataProviderRelease(provider);
        if (!font) return NG_ERROR_PLATFORM_SPECIFIC;
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        bool added = CTFontManagerRegisterGraphicsFont(font, NULL);
#pragma clang diagnostic pop
        CGFontRelease(font);
        return added ? NG_SUCCESS : NG_ERROR_PLATFORM_SPECIFIC;
    }
}

/* Controls and menus made later take the font as they are made; the ones there are get it now. The
   titles in the menu bar are drawn by the system and keep its font. */
int ng_macos_set_native_font(const char* family, float size, int weight, int italic) {
    @autoreleasepool {
        g_native.active = family != NULL;
        NSString* name = family ? [NSString stringWithUTF8String:family] : nil;
        /* asked of the font system: the family list is made once and misses fonts registered later */
        BOOL known = NO;
        if (name.length) {
            NSFontDescriptor* wanted = [NSFontDescriptor fontDescriptorWithFontAttributes:@{NSFontFamilyAttribute: name}];
            known = [wanted matchingFontDescriptorWithMandatoryKeys:[NSSet setWithObject:NSFontFamilyAttribute]] != nil;
        }
        g_native.family = known ? name : @"";
        g_native.size = size;
        g_native.weight = weight < 1 ? 400 : weight > 1000 ? 1000 : weight;
        g_native.italic = italic != 0;
        for (NSWindow* window in [NSApp windows]) ng_macos_style_tree(window.contentView);
        ng_macos_style_menu([NSApp mainMenu]);
        return NG_SUCCESS;
    }
}

int ng_macos_reduced_motion(void) {
    return [[NSWorkspace sharedWorkspace] accessibilityDisplayShouldReduceMotion] ? 1 : 0;
}

void ng_macos_double_click(unsigned int* ms, float* distance) {
    (void)distance;
    NSTimeInterval gap = [NSEvent doubleClickInterval];
    if (gap > 0) *ms = (unsigned int)(gap * 1000.0 + 0.5);
}

void ng_macos_beep(void) {
    NSBeep();
}

/* Brings the app forward. macOS 14 asks, older ones take it. */
void ng_macos_activate(void) {
    if (@available(macOS 14.0, *)) {
        [NSApp activate];
    } else {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        [NSApp activateIgnoringOtherApps:YES];
#pragma clang diagnostic pop
    }
}

int ng_macos_prefers_dark(void) {
    if (@available(macOS 10.14, *)) {
        if (!NSApp) {
            NSString* style = [[NSUserDefaults standardUserDefaults] stringForKey:@"AppleInterfaceStyle"];
            return [style isEqualToString:@"Dark"] ? 1 : 0;
        }
        NSAppearanceName name = [[NSApp effectiveAppearance]
            bestMatchFromAppearancesWithNames:@[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]];
        return [name isEqualToString:NSAppearanceNameDarkAqua] ? 1 : 0;
    }
    return 0;
}

@interface NGAppearanceWatch : NSObject
@property (nonatomic, assign) int dark;
@end

@implementation NGAppearanceWatch
- (void)observeValueForKeyPath:(NSString*)keyPath
                      ofObject:(id)object
                        change:(NSDictionary<NSKeyValueChangeKey, id>*)change
                       context:(void*)context {
    (void)keyPath;
    (void)object;
    (void)change;
    (void)context;
    int dark = ng_macos_prefers_dark();
    if (dark == self.dark) return;
    self.dark = dark;
    ng_invoke_theme_changed(dark);
}
@end

void ng_macos_watch_appearance(void) {
    static NGAppearanceWatch* watch = nil;
    if (watch || !NSApp) return;
    if (@available(macOS 10.14, *)) {
        watch = [[NGAppearanceWatch alloc] init];
        watch.dark = ng_macos_prefers_dark();
        [NSApp addObserver:watch forKeyPath:@"effectiveAppearance" options:0 context:NULL];
    }
}

int ng_macos_locales(char* buf, int cap) {
    int need = 0;
    for (NSString* tag in [NSLocale preferredLanguages]) {
        need += (int)strlen(tag.UTF8String) + 1;
    }
    if (buf && need > 0 && cap >= need) {
        char* at = buf;
        for (NSString* tag in [NSLocale preferredLanguages]) {
            size_t n = strlen(tag.UTF8String) + 1;
            memcpy(at, tag.UTF8String, n);
            at += n;
        }
    }
    return need;
}
