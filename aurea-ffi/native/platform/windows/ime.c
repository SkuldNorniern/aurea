
#include "ime.h"
#include "window.h"
#include "window_state.h"
#include "common/errors.h"
#include "common/rust_callbacks.h"
#include <imm.h>
#include <stdlib.h>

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
    return NG_SUCCESS;
}

int ng_windows_window_end_ime_composition(NGHandle window) {
    if (!window) return NG_ERROR_INVALID_HANDLE;
    ng_windows_ime_cancel((HWND)window);
    return NG_SUCCESS;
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
        case WM_IME_ENDCOMPOSITION:
            ng_windows_ime_preedit(hwnd, "", -1);
            *result = 0;
            return 1;
        default:
            return 0;
    }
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
