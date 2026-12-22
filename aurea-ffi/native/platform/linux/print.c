#include "common/print.h"
#include "common/errors.h"
#include <cairo.h>
#include <cairo-pdf.h>
#include <gtk/gtk.h>
#include <gtk/gtkunixprint.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define POINTS_PER_MM (72.0 / 25.4)
#define DEFAULT_DPI 300

typedef struct Job {
    cairo_surface_t* pdf;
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

static void copy_name(NGPrintInfo* info, const char* name) {
    strncpy(info->printer, name ? name : "", sizeof info->printer - 1);
    info->printer[sizeof info->printer - 1] = '\0';
}

int ng_print_printer(NGPrintInfo* info, unsigned char** blob, size_t* len, int* os_error) {
    *blob = NULL;
    *len = 0;
    *os_error = 0;
    if (!info->printer[0]) return NG_PRINT_NO_PRINTER;
    /* A4 until the person's page setup says otherwise. */
    info->copies = 1;
    info->from_page = 0;
    info->to_page = 0;
    info->landscape = 0;
    info->dpi = DEFAULT_DPI;
    info->width_mm = 210.0;
    info->height_mm = 297.0;
    return 1;
}

int ng_print_dialog(NGHandle window, int pages, NGPrintInfo* info, unsigned char** blob, size_t* len,
                    int* os_error) {
    (void)pages;
    *blob = NULL;
    *len = 0;
    *os_error = 0;
    GtkWindow* parent = GTK_IS_WINDOW(window) ? GTK_WINDOW(window) : NULL;
    GtkWidget* dialog = gtk_print_unix_dialog_new("Print", parent);
    GtkPrintUnixDialog* print = GTK_PRINT_UNIX_DIALOG(dialog);
    gtk_print_unix_dialog_set_embed_page_setup(print, TRUE);
    gtk_print_unix_dialog_set_support_selection(print, FALSE);
    gtk_window_set_modal(GTK_WINDOW(dialog), TRUE);
    int response = gtk_dialog_run(GTK_DIALOG(dialog));

    int status = 0;
    if (response == GTK_RESPONSE_OK) {
        GtkPrinter* printer = gtk_print_unix_dialog_get_selected_printer(print);
        if (!printer) {
            status = NG_PRINT_NO_PRINTER;
        } else {
            GtkPrintSettings* settings = gtk_print_unix_dialog_get_settings(print);
            GtkPageSetup* setup = gtk_print_unix_dialog_get_page_setup(print);
            GtkPageOrientation turn = gtk_page_setup_get_orientation(setup);
            copy_name(info, gtk_printer_get_name(printer));
            info->copies = gtk_print_settings_get_n_copies(settings);
            info->from_page = 0;
            info->to_page = 0;
            if (gtk_print_settings_get_print_pages(settings) == GTK_PRINT_PAGES_RANGES) {
                int count = 0;
                GtkPageRange* ranges = gtk_print_settings_get_page_ranges(settings, &count);
                for (int i = 0; i < count; i++) {
                    int first = ranges[i].start + 1;
                    int last = ranges[i].end + 1;
                    if (i == 0 || first < info->from_page) info->from_page = first;
                    if (i == 0 || last > info->to_page) info->to_page = last;
                }
                g_free(ranges);
            }
            info->landscape = turn == GTK_PAGE_ORIENTATION_LANDSCAPE
                || turn == GTK_PAGE_ORIENTATION_REVERSE_LANDSCAPE;
            info->dpi = gtk_print_settings_get_resolution(settings);
            if (info->dpi <= 0) info->dpi = DEFAULT_DPI;
            info->width_mm = gtk_page_setup_get_paper_width(setup, GTK_UNIT_MM);
            info->height_mm = gtk_page_setup_get_paper_height(setup, GTK_UNIT_MM);
            status = 1;
            g_object_unref(settings);
        }
    }
    gtk_widget_destroy(dialog);
    return status;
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
    if (job->path) job->pdf = cairo_pdf_surface_create(job->path, job->width, job->height);
    if (!job->path || cairo_surface_status(job->pdf) != CAIRO_STATUS_SUCCESS) {
        *os_error = job->path ? (int)cairo_surface_status(job->pdf) : 0;
        if (job->pdf) cairo_surface_destroy(job->pdf);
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

int ng_print_job_page(void* handle, const unsigned char* rgba, int width, int height, double x, double y,
                      double w, double h, int* os_error) {
    Job* job = (Job*)handle;
    *os_error = 0;
    if (width <= 0 || height <= 0) return NG_ERROR_INVALID_PARAMETER;
    int stride = cairo_format_stride_for_width(CAIRO_FORMAT_RGB24, width);
    unsigned char* pixels = (unsigned char*)malloc((size_t)stride * (size_t)height);
    if (!pixels) return NG_ERROR_PLATFORM_SPECIFIC;
    for (int row = 0; row < height; row++) {
        const unsigned char* from = rgba + (size_t)row * (size_t)width * 4;
        uint32_t* to = (uint32_t*)(pixels + (size_t)row * (size_t)stride);
        for (int col = 0; col < width; col++, from += 4) {
            unsigned char a = from[3];
            uint32_t r = a == 255 ? from[0] : ng_print_over_white(from[0], a);
            uint32_t g = a == 255 ? from[1] : ng_print_over_white(from[1], a);
            uint32_t b = a == 255 ? from[2] : ng_print_over_white(from[2], a);
            to[col] = (r << 16) | (g << 8) | b;
        }
    }
    cairo_surface_t* image = cairo_image_surface_create_for_data(pixels, CAIRO_FORMAT_RGB24, width, height, stride);
    cairo_t* cr = cairo_create(job->pdf);
    cairo_translate(cr, x, y);
    cairo_scale(cr, w / width, h / height);
    cairo_set_source_surface(cr, image, 0, 0);
    cairo_pattern_set_filter(cairo_get_source(cr), CAIRO_FILTER_BEST);
    cairo_paint(cr);
    cairo_show_page(cr);
    cairo_status_t drawn = cairo_status(cr);
    cairo_destroy(cr);
    cairo_surface_destroy(image);
    free(pixels);
    if (drawn != CAIRO_STATUS_SUCCESS) {
        *os_error = (int)drawn;
        return NG_ERROR_PLATFORM_SPECIFIC;
    }
    return 0;
}

int ng_print_job_end(void* handle, int cancel, int* os_error) {
    Job* job = (Job*)handle;
    *os_error = 0;
    cairo_surface_finish(job->pdf);
    int status = 0;
    cairo_status_t written = cairo_surface_status(job->pdf);
    if (written != CAIRO_STATUS_SUCCESS) {
        *os_error = (int)written;
        status = NG_ERROR_PLATFORM_SPECIFIC;
    } else if (!cancel && job->temp) {
        status = ng_print_cups_send(&job->info, job->path, job->title, os_error);
    }
    cairo_surface_destroy(job->pdf);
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
