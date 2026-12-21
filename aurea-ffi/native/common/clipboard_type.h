#ifndef AUREA_CLIPBOARD_TYPE_H
#define AUREA_CLIPBOARD_TYPE_H
#import <Foundation/Foundation.h>
#include <string.h>
#include <TargetConditionals.h>
#if TARGET_OS_IPHONE
#import <MobileCoreServices/MobileCoreServices.h>
#else
#import <CoreServices/CoreServices.h>
#endif

/* The pasteboard type of an Aurea format name. `text/plain` is public.utf8-plain-text and
   `image/png` is `png`. Any other MIME name (one with a '/') becomes the UTI the system derives
   from it: a type the system knows keeps its own UTI, and any other name gets the same dynamic
   `dyn.*` UTI on every run. A name without '/' is used as it is. */
static inline NSString* ng_clipboard_type(const char* format, NSString* png) {
    if (!format) return nil;
    if (!strcmp(format, "text/plain")) return @"public.utf8-plain-text";
    if (!strcmp(format, "image/png")) return png;
    NSString* name = [NSString stringWithUTF8String:format];
    if (!name || !strchr(format, '/')) return name;
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    CFStringRef uti = UTTypeCreatePreferredIdentifierForTag(kUTTagClassMIMEType, (__bridge CFStringRef)name, NULL);
#pragma clang diagnostic pop
    return uti ? (NSString*)CFBridgingRelease(uti) : nil;
}

#endif
