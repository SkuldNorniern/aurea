
#include "ime.h"
#include "window.h"
#include "window_state.h"
#include "common/errors.h"
#include "common/rust_callbacks.h"
#include <imm.h>
#include <stdlib.h>
#include <string.h>

/* A commit clears the preedit and then ends the composition; the app hears the clear once. */
static void ng_windows_ime_preedit(HWND hwnd, const char* text, int cursor) {
    NGWindow* w = ng_windows_window_state(hwnd);
    BOOL empty = !*text;
    if (w) {
        if (empty && w->ime_cleared) return;
        w->ime_cleared = empty;
    }
    ng_invoke_ime_preedit((void*)hwnd, text, cursor);
}

static int ng_windows_ime_physical(HWND hwnd, float logical) {
    float scale = ng_windows_get_scale_factor((NGHandle)hwnd);
    if (scale <= 0.0f) scale = 1.0f;
    return (int)(logical * scale + 0.5f);
}

static void ng_windows_ime_place(HWND hwnd) {
    NGWindow* state = ng_windows_window_state(hwnd);
    if (!state || !state->ime_area_set) return;
    HIMC imc = ImmGetContext(hwnd);
    if (!imc) return;

    int x = state->ime_area.left;
    int y = state->ime_area.top;
    int w = state->ime_area.right - x;
    int h = state->ime_area.bottom - y;

    COMPOSITIONFORM composition = {0};
    composition.dwStyle = CFS_POINT;
    composition.ptCurrentPos.x = x;
    composition.ptCurrentPos.y = y;
    ImmSetCompositionWindow(imc, &composition);

    CANDIDATEFORM candidate = {0};
    candidate.dwIndex = 0;
    candidate.dwStyle = CFS_EXCLUDE;
    candidate.ptCurrentPos.x = x;
    candidate.ptCurrentPos.y = y + h;
    candidate.rcArea.left = x;
    candidate.rcArea.top = y;
    candidate.rcArea.right = x + w;
    candidate.rcArea.bottom = y + h;
    ImmSetCandidateWindow(imc, &candidate);

    ImmReleaseContext(hwnd, imc);
}

int ng_windows_window_set_ime_cursor_area(NGHandle window, float x, float y, float width, float height) {
    if (!window) return NG_ERROR_INVALID_HANDLE;
    HWND hwnd = (HWND)window;
    NGWindow* w = ng_windows_window_state(hwnd);
    if (!w) return NG_ERROR_INVALID_HANDLE;
    int left = ng_windows_ime_physical(hwnd, x);
    int top = ng_windows_ime_physical(hwnd, y);
    w->ime_area.left = left;
    w->ime_area.top = top;
    w->ime_area.right = left + ng_windows_ime_physical(hwnd, width);
    w->ime_area.bottom = top + ng_windows_ime_physical(hwnd, height);
    w->ime_area_set = TRUE;
    ng_windows_ime_place(hwnd);
    return NG_SUCCESS;
}

static void ng_windows_ime_cancel(HWND hwnd) {
    HIMC imc = ImmGetContext(hwnd);
    if (!imc) return;
    if (ImmGetCompositionStringW(imc, GCS_COMPSTR, NULL, 0) > 0) {
        ImmNotifyIME(imc, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
    }
    ImmReleaseContext(hwnd, imc);
}

/* Keeps the input method out of `window`: a composition in flight is cancelled, and its context
   is detached until allowed again. */
int ng_windows_window_set_ime_allowed(NGHandle window, int allowed) {
    if (!window) return NG_ERROR_INVALID_HANDLE;
    HWND hwnd = (HWND)window;
    NGWindow* w = ng_windows_window_state(hwnd);
    if (!w) return NG_ERROR_INVALID_HANDLE;

    BOOL blocked = !allowed;
    if (blocked == w->ime_blocked) return NG_SUCCESS;
    if (blocked) {
        ng_windows_ime_cancel(hwnd);
        w->ime_saved = ImmAssociateContext(hwnd, NULL);
    } else {
        ImmAssociateContextEx(hwnd, w->ime_saved, w->ime_saved ? 0 : IACE_DEFAULT);
        w->ime_saved = NULL;
    }
    w->ime_blocked = blocked;
    ng_invoke_keyboard_changed();
    return NG_SUCCESS;
}

int ng_windows_window_end_ime_composition(NGHandle window) {
    if (!window) return NG_ERROR_INVALID_HANDLE;
    ng_windows_ime_cancel((HWND)window);
    return NG_SUCCESS;
}

static int ng_windows_ime_units(const char* text, int length) {
    return length > 0 ? MultiByteToWideChar(CP_UTF8, 0, text, length, NULL, 0) : 0;
}

int ng_windows_window_set_ime_text(NGHandle window, const char* text, int length, int start, int end) {
    if (!window) return NG_ERROR_INVALID_HANDLE;
    NGWindow* w = ng_windows_window_state((HWND)window);
    if (!w) return NG_ERROR_INVALID_HANDLE;
    if (text && (start < 0 || end < start || length < end)) return NG_ERROR_INVALID_PARAMETER;

    free(w->ime_text);
    w->ime_text = NULL;
    if (!text) return NG_SUCCESS;

    int units = ng_windows_ime_units(text, length);
    wchar_t* wide = (wchar_t*)malloc(((size_t)units + 1) * sizeof(wchar_t));
    if (!wide) return NG_ERROR_PLATFORM_SPECIFIC;
    if (units > 0) MultiByteToWideChar(CP_UTF8, 0, text, length, wide, units);
    wide[units] = L'\0';
    w->ime_text = wide;
    w->ime_text_length = units;
    w->ime_text_start = ng_windows_ime_units(text, start);
    w->ime_text_end = ng_windows_ime_units(text, end);
    return NG_SUCCESS;
}

/* Characters from the end of the selection to unit `at`, negative before it. */
static int ng_windows_ime_chars(const NGWindow* w, int at) {
    int from = at < w->ime_text_end ? at : w->ime_text_end;
    int to = at < w->ime_text_end ? w->ime_text_end : at;
    int chars = 0;
    for (int i = from; i < to; i++) {
        if (!IS_LOW_SURROGATE(w->ime_text[i])) chars++;
    }
    return at < w->ime_text_end ? -chars : chars;
}

/* Fills `out` with the text and its selection; without `out`, only the size it needs. */
static LRESULT ng_windows_ime_reconvert(const NGWindow* w, RECONVERTSTRING* out) {
    DWORD size = (DWORD)(sizeof(RECONVERTSTRING) + ((size_t)w->ime_text_length + 1) * sizeof(wchar_t));
    if (!out) return (LRESULT)size;
    if (out->dwSize < size) return 0;
    out->dwVersion = 0;
    out->dwStrLen = (DWORD)w->ime_text_length;
    out->dwStrOffset = sizeof(RECONVERTSTRING);
    out->dwCompStrLen = (DWORD)(w->ime_text_end - w->ime_text_start);
    out->dwCompStrOffset = (DWORD)((size_t)w->ime_text_start * sizeof(wchar_t));
    out->dwTargetStrLen = out->dwCompStrLen;
    out->dwTargetStrOffset = out->dwCompStrOffset;
    memcpy((char*)out + out->dwStrOffset, w->ime_text, ((size_t)w->ime_text_length + 1) * sizeof(wchar_t));
    return (LRESULT)size;
}

/* The input method picked what to convert, such as the word at the caret. */
static LRESULT ng_windows_ime_picked(HWND hwnd, const NGWindow* w, const RECONVERTSTRING* pick) {
    if (!pick) return FALSE;
    DWORD start = pick->dwCompStrOffset / sizeof(wchar_t);
    DWORD length = (DWORD)w->ime_text_length;
    if (start > length || pick->dwCompStrLen > length - start) return FALSE;
    int from = (int)start;
    int to = from + (int)pick->dwCompStrLen;
    ng_invoke_ime_select((void*)hwnd, ng_windows_ime_chars(w, from), ng_windows_ime_chars(w, to), 0);
    return TRUE;
}

/* 1 when answered; without text the system answers. */
static int ng_windows_ime_request(HWND hwnd, WPARAM request, LPARAM lParam, LRESULT* result) {
    NGWindow* w = ng_windows_window_state(hwnd);
    if (!w || !w->ime_text) return 0;
    switch (request) {
        case IMR_RECONVERTSTRING:
        case IMR_DOCUMENTFEED:
            *result = ng_windows_ime_reconvert(w, (RECONVERTSTRING*)lParam);
            return 1;
        case IMR_CONFIRMRECONVERTSTRING:
            *result = ng_windows_ime_picked(hwnd, w, (const RECONVERTSTRING*)lParam);
            return 1;
        default:
            return 0;
    }
}

static char* ng_windows_ime_string(HIMC imc, DWORD kind, LONG* units) {
    LONG bytes = ImmGetCompositionStringW(imc, kind, NULL, 0);
    if (units) *units = 0;
    if (bytes < 0) return NULL;

    LONG count = bytes / (LONG)sizeof(wchar_t);
    wchar_t* wide = (wchar_t*)malloc((size_t)bytes + sizeof(wchar_t));
    if (!wide) return NULL;
    if (bytes > 0) ImmGetCompositionStringW(imc, kind, wide, (DWORD)bytes);
    wide[count] = L'\0';

    int len = WideCharToMultiByte(CP_UTF8, 0, wide, (int)count, NULL, 0, NULL, NULL);
    char* utf8 = (char*)malloc((size_t)len + 1);
    if (utf8) {
        if (len > 0) WideCharToMultiByte(CP_UTF8, 0, wide, (int)count, utf8, len, NULL, NULL);
        utf8[len] = '\0';
    }
    if (units) *units = count;
    free(wide);
    return utf8;
}

static int ng_windows_ime_cursor(HIMC imc) {
    LONG cursor = ImmGetCompositionStringW(imc, GCS_CURSORPOS, NULL, 0);
    if (cursor < 0) return -1;

    LONG bytes = ImmGetCompositionStringW(imc, GCS_COMPSTR, NULL, 0);
    if (bytes <= 0) return 0;
    LONG count = bytes / (LONG)sizeof(wchar_t);
    if (cursor > count) cursor = count;

    wchar_t* wide = (wchar_t*)malloc((size_t)bytes);
    if (!wide) return -1;
    ImmGetCompositionStringW(imc, GCS_COMPSTR, wide, (DWORD)bytes);
    int offset = WideCharToMultiByte(CP_UTF8, 0, wide, (int)cursor, NULL, 0, NULL, NULL);
    free(wide);
    return offset;
}

static void ng_windows_ime_composition(HWND hwnd, LPARAM flags) {
    HIMC imc = ImmGetContext(hwnd);
    if (!imc) return;

    if (flags & GCS_RESULTSTR) {
        char* result = ng_windows_ime_string(imc, GCS_RESULTSTR, NULL);
        if (result && result[0] != '\0') ng_invoke_text_input((void*)hwnd, result);
        free(result);
    }

    if (flags & GCS_COMPSTR) {
        char* composing = ng_windows_ime_string(imc, GCS_COMPSTR, NULL);
        int cursor = (flags & GCS_CURSORPOS) ? ng_windows_ime_cursor(imc) : -1;
        ng_windows_ime_preedit(hwnd, composing ? composing : "", cursor);
        free(composing);
    } else if (flags & GCS_RESULTSTR) {
        ng_windows_ime_preedit(hwnd, "", -1);
    }

    ImmReleaseContext(hwnd, imc);
}

int ng_windows_ime_message(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam, LRESULT* result) {
    switch (msg) {
        case WM_IME_SETCONTEXT:
            if (wParam) lParam &= ~ISC_SHOWUICOMPOSITIONWINDOW;
            *result = DefWindowProcW(hwnd, msg, wParam, lParam);
            return 1;
        case WM_IME_STARTCOMPOSITION:
            ng_windows_ime_place(hwnd);
            *result = 0;
            return 1;
        case WM_IME_COMPOSITION:
            ng_windows_ime_composition(hwnd, lParam);
            ng_windows_ime_place(hwnd);
            *result = 0;
            return 1;
        case WM_IME_NOTIFY:
            if (wParam == IMN_SETCONVERSIONMODE || wParam == IMN_SETOPENSTATUS) {
                ng_invoke_keyboard_changed();
            }
            return 0;
        case WM_IME_REQUEST:
            return ng_windows_ime_request(hwnd, wParam, lParam, result);
        case WM_IME_ENDCOMPOSITION:
            ng_windows_ime_preedit(hwnd, "", -1);
            *result = 0;
            return 1;
        default:
            return 0;
    }
}

BOOL ng_windows_ime_types_native(HWND hwnd) {
    HIMC imc = hwnd ? ImmGetContext(hwnd) : NULL;
    if (!imc) return FALSE;
    DWORD conversion = 0;
    DWORD sentence = 0;
    BOOL native = ImmGetOpenStatus(imc) && ImmGetConversionStatus(imc, &conversion, &sentence) &&
                  (conversion & IME_CMODE_NATIVE);
    ImmReleaseContext(hwnd, imc);
    return native;
}

void ng_windows_ime_complete(HWND hwnd) {
    HIMC imc = ImmGetContext(hwnd);
    if (!imc) return;
    /* The result arrives as WM_IME_COMPOSITION before this returns. */
    if (ImmGetCompositionStringW(imc, GCS_COMPSTR, NULL, 0) > 0) {
        ImmNotifyIME(imc, NI_COMPOSITIONSTR, CPS_COMPLETE, 0);
    }
    ImmReleaseContext(hwnd, imc);
}
