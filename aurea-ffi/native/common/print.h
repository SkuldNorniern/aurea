#ifndef NATIVE_GUI_PRINT_H
#define NATIVE_GUI_PRINT_H

#include "common/types.h"
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/* No printer is installed, or the named one does not exist. */
#define NG_PRINT_NO_PRINTER -100
#define NG_PRINT_NAME_LEN 256

/* What the app reads from the dialog. Mirrors `PrintInfo` in aurea-ffi. The paper is the page as it
   comes out, so a landscape page is wider than tall. */
typedef struct NGPrintInfo {
    char printer[NG_PRINT_NAME_LEN];
    int copies;
    /* 1-based, inclusive; 0 and 0 print every page. */
    int from_page;
    int to_page;
    int landscape;
    int dpi;
    double width_mm;
    double height_mm;
} NGPrintInfo;

/* Where a page can be drawn, in the job's device units, top-left origin. */
typedef struct NGPrintArea {
    double x;
    double y;
    double width;
    double height;
} NGPrintArea;

/* The system print dialog over `window`. 1 when the person printed, 0 when they cancelled, or a
   negative error. `blob` is the system's own settings, kept for `ng_print_job_start`; free it with
   `ng_print_free`. It may be NULL. */
int ng_print_dialog(NGHandle window, int pages, NGPrintInfo* info, unsigned char** blob, size_t* len,
                    int* os_error);
/* The named printer's defaults, filled into `info`; `info->printer` is the name. */
int ng_print_printer(NGPrintInfo* info, unsigned char** blob, size_t* len, int* os_error);
void ng_print_free(unsigned char* blob);

/* Starts a document. Call every job function on the thread that started it. `output` is a file the
   job writes instead of printing, or NULL. NULL on failure, with the error in `status`. */
void* ng_print_job_start(const NGPrintInfo* info, const unsigned char* blob, size_t len,
                         const char* title, const char* output, int* status, int* os_error);
int ng_print_job_area(void* job, NGPrintArea* area);
/* Draws one page from straight-alpha RGBA into the rectangle, in the units of the area. */
int ng_print_job_page(void* job, const unsigned char* rgba, int width, int height, double x, double y,
                      double w, double h, int* os_error);
/* Ends the job and frees it: sends it on, or throws it away when `cancel` is set. */
int ng_print_job_end(void* job, int cancel, int* os_error);

/* Hands a PDF file to the system's print path. */
int ng_print_pdf(const char* path, int* os_error);

#ifndef _WIN32
/* CUPS side of the Unix backends. The file a job writes: `output` when there is one, else a fresh
   temporary PDF, which `temp` flags. Free the path with `free`. */
char* ng_print_cups_target(const char* output, int* temp);
/* Sends a PDF to the printer in `info` with `lp`, fitted to the page. */
int ng_print_cups_send(const NGPrintInfo* info, const char* path, const char* title, int* os_error);
/* Sends a PDF to the default printer. */
int ng_print_cups_pdf(const char* path, int* os_error);
#endif

/* A page pixel over white paper. */
static inline unsigned char ng_print_over_white(unsigned char c, unsigned char a) {
    return (unsigned char)((c * a + 255 * (255 - a) + 127) / 255);
}

#ifdef __cplusplus
}
#endif

#endif
