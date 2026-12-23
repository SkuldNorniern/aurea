#include "common.h"
#include "../elements.h"
#include "../utils.h"
#include "common/errors.h"
#include <windows.h>
#include <stdlib.h>

NGHandle ng_windows_create_combo_box(void) {
    HWND hwnd = CreateWindowExW(
        0,
        L"COMBOBOX",
        NULL,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | CBS_DROPDOWNLIST | CBS_HASSTRINGS,
        0, 0, 200, 200,
        ng_windows_detached_parent(),
        NULL,
        GetModuleHandleW(NULL),
        NULL
    );
    
    return (NGHandle)hwnd;
}

int ng_windows_combo_box_add_item(NGHandle combo_box, const char* item) {
    if (!combo_box || !item) return NG_ERROR_INVALID_PARAMETER;
    
    HWND hwnd = (HWND)combo_box;
    wchar_t* wide = ng_windows_utf8_to_wide(item);
    if (!wide) return NG_ERROR_INVALID_PARAMETER;
    int index = (int)SendMessageW(hwnd, CB_ADDSTRING, 0, (LPARAM)wide);
    free(wide);
    
    if (index == CB_ERR || index == CB_ERRSPACE) {
        return NG_ERROR_CREATION_FAILED;
    }
    
    return NG_SUCCESS;
}

int ng_windows_combo_box_set_selected(NGHandle combo_box, int index) {
    if (!combo_box) return NG_ERROR_INVALID_HANDLE;
    
    HWND hwnd = (HWND)combo_box;
    int count = (int)SendMessage(hwnd, CB_GETCOUNT, 0, 0);
    
    if (index < -1 || index >= count) {
        return NG_ERROR_INVALID_PARAMETER;
    }
    
    SendMessage(hwnd, CB_SETCURSEL, (WPARAM)index, 0); /* -1 shows no item */
    return NG_SUCCESS;
}

int ng_windows_combo_box_get_selected(NGHandle combo_box) {
    if (!combo_box) return -1;
    
    HWND hwnd = (HWND)combo_box;
    return (int)SendMessage(hwnd, CB_GETCURSEL, 0, 0);
}

int ng_windows_combo_box_clear(NGHandle combo_box) {
    if (!combo_box) return NG_ERROR_INVALID_HANDLE;
    
    HWND hwnd = (HWND)combo_box;
    SendMessage(hwnd, CB_RESETCONTENT, 0, 0);
    return NG_SUCCESS;
}

int ng_windows_combo_box_set_enabled(NGHandle combo_box, int enabled) {
    if (!combo_box) return NG_ERROR_INVALID_HANDLE;
    
    EnableWindow((HWND)combo_box, enabled ? TRUE : FALSE);
    return NG_SUCCESS;
}

void ng_windows_combo_box_invalidate(NGHandle combo_box) {
    if (!combo_box) return;
    InvalidateRect((HWND)combo_box, NULL, FALSE);
}

