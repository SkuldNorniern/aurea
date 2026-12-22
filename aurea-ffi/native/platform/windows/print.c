#include "common/print.h"
#include "utils.h"
#include "common/errors.h"
#include <windows.h>
#include <commdlg.h>
#include <shellapi.h>
#include <winspool.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>

#define STRIP_ROWS 256

typedef struct Job {
    HDC dc;
} Job;

static int rounded(double v) {
    return (int)floor(v + 0.5);
}

static void narrow_into(const wchar_t* wide, char* out, size_t cap) {
    out[0] = '\0';
    if (wide) WideCharToMultiByte(CP_UTF8, 0, wide, -1, out, (int)cap, NULL, NULL);
    out[cap - 1] = '\0';
}

static size_t devmode_size(const DEVMODEW* dm) {
    return (size_t)dm->dmSize + dm->dmDriverExtra;
}

/* The settings blob is a DEVMODE; a copy the job can change. */
static DEVMODEW* devmode_from(const unsigned char* blob, size_t len) {
    if (!blob || len < sizeof(DEVMODEW)) return NULL;
    DEVMODEW* dm = (DEVMODEW*)malloc(len);
    if (!dm) return NULL;
    memcpy(dm, blob, len);
    if (devmode_size(dm) > len) {
        free(dm);
        return NULL;
    }
    return dm;
}

/* Paper and resolution as the printer's own device context reports them. */
static int fill_geometry(NGPrintInfo* info, const wchar_t* name, DEVMODEW* dm) {
    HDC dc = CreateDCW(L"WINSPOOL", name, NULL, dm);
    if (!dc) return (int)GetLastError();
    int dpi_x = GetDeviceCaps(dc, LOGPIXELSX);
    int dpi_y = GetDeviceCaps(dc, LOGPIXELSY);
    int wide = GetDeviceCaps(dc, PHYSICALWIDTH);
    int tall = GetDeviceCaps(dc, PHYSICALHEIGHT);
    DeleteDC(dc);
    if (dpi_x <= 0 || dpi_y <= 0) return ERROR_INVALID_DATA;
    info->dpi = dpi_x;
    info->width_mm = wide * 25.4 / dpi_x;
    info->height_mm = tall * 25.4 / dpi_y;
    info->landscape = dm && (dm->dmFields & DM_ORIENTATION) ? dm->dmOrientation == DMORIENT_LANDSCAPE
                                                           : wide > tall;
    return 0;
}

static unsigned char* blob_of(const DEVMODEW* dm, size_t* len) {
    size_t size = devmode_size(dm);
    unsigned char* copy = (unsigned char*)malloc(size);
    if (!copy) return NULL;
    memcpy(copy, dm, size);
    *len = size;
    return copy;
}

void ng_print_free(unsigned char* blob) {
    free(blob);
}

int ng_print_printer(NGPrintInfo* info, unsigned char** blob, size_t* len, int* os_error) {
    *blob = NULL;
    *len = 0;
    *os_error = 0;
    wchar_t* name = ng_windows_utf8_to_wide(info->printer);
    if (!name || !*name) {
        free(name);
        return NG_PRINT_NO_PRINTER;
    }
    HANDLE printer = NULL;
    if (!OpenPrinterW(name, &printer, NULL)) {
        free(name);
        return NG_PRINT_NO_PRINTER;
    }
    int status = NG_ERROR_PLATFORM_SPECIFIC;
    LONG size = DocumentPropertiesW(NULL, printer, name, NULL, NULL, 0);
    DEVMODEW* dm = size >= (LONG)sizeof(DEVMODEW) ? (DEVMODEW*)malloc((size_t)size) : NULL;
    if (dm && DocumentPropertiesW(NULL, printer, name, dm, NULL, DM_OUT_BUFFER) == IDOK) {
        *os_error = fill_geometry(info, name, dm);
        if (*os_error == 0) {
            info->copies = 1;
            info->from_page = 0;
            info->to_page = 0;
            *blob = blob_of(dm, len);
            status = *blob ? 1 : NG_ERROR_PLATFORM_SPECIFIC;
        }
    } else {
        *os_error = (int)GetLastError();
    }
    free(dm);
    ClosePrinter(printer);
    free(name);
    return status;
}

int ng_print_dialog(NGHandle window, int pages, NGPrintInfo* info, unsigned char** blob, size_t* len,
                    int* os_error) {
    *blob = NULL;
    *len = 0;
    *os_error = 0;
    HWND owner = window ? (HWND)window : GetActiveWindow();
    if (!owner) return NG_ERROR_INVALID_PARAMETER;

    HRESULT init = CoInitializeEx(NULL, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    PRINTPAGERANGE range = {1, 1};
    PRINTDLGEXW pd;
    memset(&pd, 0, sizeof pd);
    pd.lStructSize = sizeof pd;
    pd.hwndOwner = owner;
    pd.Flags = PD_ALLPAGES | PD_NOSELECTION | PD_NOCURRENTPAGE | PD_USEDEVMODECOPIESANDCOLLATE;
    if (pages <= 0) pd.Flags |= PD_NOPAGENUMS;
    pd.nStartPage = START_PAGE_GENERAL;
    pd.nCopies = 1;
    pd.nMaxPageRanges = 1;
    pd.lpPageRanges = &range;
    pd.nMinPage = 1;
    pd.nMaxPage = pages > 0 ? (DWORD)pages : 1;

    ng_windows_modal_begin(owner);
    HRESULT shown = PrintDlgExW(&pd);
    ng_windows_modal_end(owner);

    int status = 0;
    if (shown != S_OK) {
        DWORD detail = CommDlgExtendedError();
        status = detail == PDERR_NODEFAULTPRN || detail == PDERR_NODEVICES ? NG_PRINT_NO_PRINTER
                                                                           : NG_ERROR_PLATFORM_SPECIFIC;
        *os_error = (int)(detail ? detail : (DWORD)shown);
    } else if (pd.dwResultAction == PD_RESULT_PRINT) {
        DEVMODEW* dm = pd.hDevMode ? (DEVMODEW*)GlobalLock(pd.hDevMode) : NULL;
        DEVNAMES* names = pd.hDevNames ? (DEVNAMES*)GlobalLock(pd.hDevNames) : NULL;
        if (!dm || !names || dm->dmSize == 0) {
            status = NG_PRINT_NO_PRINTER;
        } else {
            const wchar_t* printer = (const wchar_t*)((const char*)names + names->wDeviceOffset * sizeof(wchar_t));
            narrow_into(printer, info->printer, sizeof info->printer);
            *os_error = fill_geometry(info, printer, dm);
            if (*os_error != 0) {
                status = NG_ERROR_PLATFORM_SPECIFIC;
            } else {
                info->copies = (dm->dmFields & DM_COPIES) && dm->dmCopies > 0 ? dm->dmCopies : (int)pd.nCopies;
                info->from_page = 0;
                info->to_page = 0;
                if ((pd.Flags & PD_PAGENUMS) && pd.nPageRanges > 0) {
                    DWORD first = pd.lpPageRanges[0].nFromPage;
                    DWORD last = pd.lpPageRanges[0].nToPage;
                    for (DWORD i = 1; i < pd.nPageRanges; i++) {
                        if (pd.lpPageRanges[i].nFromPage < first) first = pd.lpPageRanges[i].nFromPage;
                        if (pd.lpPageRanges[i].nToPage > last) last = pd.lpPageRanges[i].nToPage;
                    }
                    info->from_page = (int)first;
                    info->to_page = (int)last;
                }
                *blob = blob_of(dm, len);
                status = *blob ? 1 : NG_ERROR_PLATFORM_SPECIFIC;
            }
        }
        if (names) GlobalUnlock(pd.hDevNames);
        if (dm) GlobalUnlock(pd.hDevMode);
    }
    if (pd.hDevMode) GlobalFree(pd.hDevMode);
    if (pd.hDevNames) GlobalFree(pd.hDevNames);
    if (SUCCEEDED(init)) CoUninitialize();
    return status;
}

void* ng_print_job_start(const NGPrintInfo* info, const unsigned char* blob, size_t len,
                         const char* title, const char* output, int* status, int* os_error) {
    *status = NG_ERROR_PLATFORM_SPECIFIC;
    *os_error = 0;
    wchar_t* name = ng_windows_utf8_to_wide(info->printer);
    if (!name || !*name) {
        free(name);
        *status = NG_PRINT_NO_PRINTER;
        return NULL;
    }
    DEVMODEW* dm = devmode_from(blob, len);
    if (dm) {
        if (info->copies > 0) {
            dm->dmFields |= DM_COPIES;
            dm->dmCopies = (short)info->copies;
        }
        dm->dmFields |= DM_ORIENTATION;
        dm->dmOrientation = info->landscape ? DMORIENT_LANDSCAPE : DMORIENT_PORTRAIT;
    }
    HDC dc = CreateDCW(L"WINSPOOL", name, NULL, dm);
    free(dm);
    free(name);
    if (!dc) {
        *os_error = (int)GetLastError();
        if (*os_error == ERROR_INVALID_PRINTER_NAME) *status = NG_PRINT_NO_PRINTER;
        return NULL;
    }
    wchar_t* doc = title && *title ? ng_windows_utf8_to_wide(title) : NULL;
    wchar_t* file = output && *output ? ng_windows_utf8_to_wide(output) : NULL;
    DOCINFOW di;
    memset(&di, 0, sizeof di);
    di.cbSize = sizeof di;
    di.lpszDocName = doc ? doc : L"Aurea";
    di.lpszOutput = file;
    int started = StartDocW(dc, &di);
    if (started <= 0) *os_error = (int)GetLastError();
    free(doc);
    free(file);
    Job* job = started > 0 ? (Job*)malloc(sizeof(Job)) : NULL;
    if (!job) {
        if (started > 0) AbortDoc(dc);
        DeleteDC(dc);
        return NULL;
    }
    job->dc = dc;
    *status = 0;
    return job;
}

int ng_print_job_area(void* handle, NGPrintArea* area) {
    Job* job = (Job*)handle;
    area->x = 0;
    area->y = 0;
    area->width = GetDeviceCaps(job->dc, HORZRES);
    area->height = GetDeviceCaps(job->dc, VERTRES);
    return 0;
}

static void convert_rows(const unsigned char* rgba, int width, int rows, unsigned char* out) {
    for (size_t i = 0, n = (size_t)width * (size_t)rows; i < n; i++) {
        const unsigned char* p = rgba + i * 4;
        unsigned char* q = out + i * 4;
        unsigned char a = p[3];
        q[0] = a == 255 ? p[2] : ng_print_over_white(p[2], a);
        q[1] = a == 255 ? p[1] : ng_print_over_white(p[1], a);
        q[2] = a == 255 ? p[0] : ng_print_over_white(p[0], a);
        q[3] = 0;
    }
}

int ng_print_job_page(void* handle, const unsigned char* rgba, int width, int height, double x, double y,
                      double w, double h, int* os_error) {
    Job* job = (Job*)handle;
    *os_error = 0;
    if (width <= 0 || height <= 0) return NG_ERROR_INVALID_PARAMETER;
    int rows_max = height < STRIP_ROWS ? height : STRIP_ROWS;
    unsigned char* strip = (unsigned char*)malloc((size_t)width * 4 * (size_t)rows_max);
    if (!strip) return NG_ERROR_PLATFORM_SPECIFIC;
    if (StartPage(job->dc) <= 0) {
        *os_error = (int)GetLastError();
        free(strip);
        return NG_ERROR_PLATFORM_SPECIFIC;
    }
    SetStretchBltMode(job->dc, HALFTONE);
    SetBrushOrgEx(job->dc, 0, 0, NULL);

    BITMAPINFO info;
    memset(&info, 0, sizeof info);
    info.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    info.bmiHeader.biWidth = width;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;

    int failed = 0;
    int left = rounded(x);
    int right = rounded(x + w);
    for (int row = 0; row < height && !failed; row += STRIP_ROWS) {
        int rows = height - row < STRIP_ROWS ? height - row : STRIP_ROWS;
        int top = rounded(y + h * row / height);
        int bottom = rounded(y + h * (row + rows) / height);
        if (bottom <= top || right <= left) continue;
        convert_rows(rgba + (size_t)row * (size_t)width * 4, width, rows, strip);
        info.bmiHeader.biHeight = -rows;
        int drawn = StretchDIBits(job->dc, left, top, right - left, bottom - top, 0, 0, width, rows,
                                  strip, &info, DIB_RGB_COLORS, SRCCOPY);
        if (drawn == GDI_ERROR) {
            *os_error = (int)GetLastError();
            failed = 1;
        }
    }
    free(strip);
    if (EndPage(job->dc) <= 0 && !failed) {
        *os_error = (int)GetLastError();
        failed = 1;
    }
    return failed ? NG_ERROR_PLATFORM_SPECIFIC : 0;
}

int ng_print_job_end(void* handle, int cancel, int* os_error) {
    Job* job = (Job*)handle;
    *os_error = 0;
    int status = 0;
    if (cancel) {
        AbortDoc(job->dc);
    } else if (EndDoc(job->dc) <= 0) {
        *os_error = (int)GetLastError();
        status = NG_ERROR_PLATFORM_SPECIFIC;
    }
    DeleteDC(job->dc);
    free(job);
    return status;
}

int ng_print_pdf(const char* path, int* os_error) {
    *os_error = 0;
    wchar_t* file = ng_windows_utf8_to_wide(path);
    if (!file) return NG_ERROR_PLATFORM_SPECIFIC;
    INT_PTR result = (INT_PTR)ShellExecuteW(NULL, L"print", file, NULL, NULL, SW_HIDE);
    free(file);
    if (result > 32) return 0;
    *os_error = (int)result;
    return NG_ERROR_PLATFORM_SPECIFIC;
}
