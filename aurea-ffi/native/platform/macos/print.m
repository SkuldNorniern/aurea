#import "common/print.h"
#import "common/errors.h"
#import <Cocoa/Cocoa.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define POINTS_PER_MM (72.0 / 25.4)
#define DEFAULT_DPI 300

typedef struct Job {
    CGContextRef pdf;
    NGPrintInfo info;
    char* path;
    char* title;
    int temp;
    double width;
    double height;
} Job;

void ng_print_free(unsigned char* blob) {
    free(blob);
}

/* The printer, copies, orientation and paper out of a print info, as the page comes out. */
static void read_info(NSPrintInfo* printInfo, NGPrintInfo* info) {
    NSString* name = printInfo.printer.name;
    strlcpy(info->printer, name ? name.UTF8String : "", sizeof info->printer);
    BOOL landscape = printInfo.orientation == NSPaperOrientationLandscape;
    NSSize paper = printInfo.paperSize;
    if (landscape != (paper.width > paper.height)) {
        CGFloat swap = paper.width;
        paper.width = paper.height;
        paper.height = swap;
    }
    info->landscape = landscape ? 1 : 0;
    info->width_mm = paper.width / POINTS_PER_MM;
    info->height_mm = paper.height / POINTS_PER_MM;
    info->dpi = DEFAULT_DPI;
}

int ng_print_printer(NGPrintInfo* info, unsigned char** blob, size_t* len, int* os_error) {
    *blob = NULL;
    *len = 0;
    *os_error = 0;
    @autoreleasepool {
        NSPrinter* printer = info->printer[0] ? [NSPrinter printerWithName:[NSString stringWithUTF8String:info->printer]] : nil;
        if (!printer) return NG_PRINT_NO_PRINTER;
        NSPrintInfo* printInfo = [[NSPrintInfo sharedPrintInfo] copy];
        printInfo.printer = printer;
        read_info(printInfo, info);
        info->copies = 1;
        info->from_page = 0;
        info->to_page = 0;
    }
    return 1;
}

int ng_print_dialog(NGHandle window, int pages, NGPrintInfo* info, unsigned char** blob, size_t* len,
                    int* os_error) {
    (void)window;
    *blob = NULL;
    *len = 0;
    *os_error = 0;
    @autoreleasepool {
        if (![NSThread isMainThread]) return NG_ERROR_PLATFORM_SPECIFIC;
        NSPrintInfo* printInfo = [[NSPrintInfo sharedPrintInfo] copy];
        if (pages > 0) {
            printInfo.dictionary[NSPrintFirstPage] = @1;
            printInfo.dictionary[NSPrintLastPage] = @(pages);
        }
        NSPrintPanel* panel = [NSPrintPanel printPanel];
        panel.options = NSPrintPanelShowsCopies | NSPrintPanelShowsPageRange | NSPrintPanelShowsPaperSize
            | NSPrintPanelShowsOrientation | NSPrintPanelShowsPreview;
        if ([panel runModalWithPrintInfo:printInfo] != NSModalResponseOK) return 0;
        if (!printInfo.printer) return NG_PRINT_NO_PRINTER;
        read_info(printInfo, info);
        info->copies = [printInfo.dictionary[NSPrintCopies] intValue];
        if (info->copies < 1) info->copies = 1;
        info->from_page = 0;
        info->to_page = 0;
        if (![printInfo.dictionary[NSPrintAllPages] boolValue]) {
            info->from_page = [printInfo.dictionary[NSPrintFirstPage] intValue];
            info->to_page = [printInfo.dictionary[NSPrintLastPage] intValue];
        }
    }
    return 1;
}

void* ng_print_job_start(const NGPrintInfo* info, const unsigned char* blob, size_t len,
                         const char* title, const char* output, int* status, int* os_error) {
    (void)blob;
    (void)len;
    *status = NG_ERROR_PLATFORM_SPECIFIC;
    *os_error = 0;
    if (!info->printer[0] && !(output && *output)) {
        *status = NG_PRINT_NO_PRINTER;
        return NULL;
    }
    Job* job = (Job*)calloc(1, sizeof(Job));
    if (!job) return NULL;
    job->info = *info;
    job->width = info->width_mm * POINTS_PER_MM;
    job->height = info->height_mm * POINTS_PER_MM;
    job->title = strdup(title ? title : "");
    job->path = ng_print_cups_target(output, &job->temp);
    if (job->path) {
        CFURLRef url = CFURLCreateFromFileSystemRepresentation(NULL, (const UInt8*)job->path, (CFIndex)strlen(job->path), false);
        CGRect box = CGRectMake(0, 0, job->width, job->height);
        CFStringRef name = CFStringCreateWithCString(NULL, job->title, kCFStringEncodingUTF8);
        CFMutableDictionaryRef aux = CFDictionaryCreateMutable(NULL, 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
        if (name) CFDictionarySetValue(aux, kCGPDFContextTitle, name);
        job->pdf = url ? CGPDFContextCreateWithURL(url, &box, aux) : NULL;
        CFRelease(aux);
        if (name) CFRelease(name);
        if (url) CFRelease(url);
    }
    if (!job->pdf) {
        if (job->temp && job->path) unlink(job->path);
        free(job->path);
        free(job->title);
        free(job);
        return NULL;
    }
    *status = 0;
    return job;
}

int ng_print_job_area(void* handle, NGPrintArea* area) {
    Job* job = (Job*)handle;
    area->x = 0;
    area->y = 0;
    area->width = job->width;
    area->height = job->height;
    return 0;
}

static void free_pixels(void* info, const void* data, size_t size) {
    (void)info;
    (void)size;
    free((void*)data);
}

int ng_print_job_page(void* handle, const unsigned char* rgba, int width, int height, double x, double y,
                      double w, double h, int* os_error) {
    Job* job = (Job*)handle;
    *os_error = 0;
    if (width <= 0 || height <= 0) return NG_ERROR_INVALID_PARAMETER;
    size_t count = (size_t)width * (size_t)height;
    unsigned char* pixels = (unsigned char*)malloc(count * 4);
    if (!pixels) return NG_ERROR_PLATFORM_SPECIFIC;
    for (size_t i = 0; i < count; i++) {
        const unsigned char* from = rgba + i * 4;
        unsigned char a = from[3];
        pixels[i * 4] = a == 255 ? from[0] : ng_print_over_white(from[0], a);
        pixels[i * 4 + 1] = a == 255 ? from[1] : ng_print_over_white(from[1], a);
        pixels[i * 4 + 2] = a == 255 ? from[2] : ng_print_over_white(from[2], a);
        pixels[i * 4 + 3] = 255;
    }
    CGDataProviderRef provider = CGDataProviderCreateWithData(NULL, pixels, count * 4, free_pixels);
    CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
    CGImageRef image = provider ? CGImageCreate((size_t)width, (size_t)height, 8, 32, (size_t)width * 4, space,
                                                kCGImageAlphaNoneSkipLast | kCGBitmapByteOrderDefault, provider,
                                                NULL, true, kCGRenderingIntentDefault)
                                : NULL;
    CGColorSpaceRelease(space);
    if (provider) CGDataProviderRelease(provider);
    else free(pixels);
    if (!image) return NG_ERROR_PLATFORM_SPECIFIC;
    CGPDFContextBeginPage(job->pdf, NULL);
    CGContextSetInterpolationQuality(job->pdf, kCGInterpolationHigh);
    /* The area is top-left; a PDF page is bottom-left. */
    CGContextDrawImage(job->pdf, CGRectMake(x, job->height - y - h, w, h), image);
    CGPDFContextEndPage(job->pdf);
    CGImageRelease(image);
    return 0;
}

int ng_print_job_end(void* handle, int cancel, int* os_error) {
    Job* job = (Job*)handle;
    *os_error = 0;
    CGPDFContextClose(job->pdf);
    CGContextRelease(job->pdf);
    int status = 0;
    if (!cancel && job->temp) status = ng_print_cups_send(&job->info, job->path, job->title, os_error);
    if (job->temp || cancel) unlink(job->path);
    free(job->path);
    free(job->title);
    free(job);
    return status;
}

int ng_print_pdf(const char* path, int* os_error) {
    *os_error = 0;
    return ng_print_cups_pdf(path, os_error);
}
