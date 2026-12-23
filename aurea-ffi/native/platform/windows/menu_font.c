#include "menu_font.h"
#include "utils.h"
#include "window_state.h"
#include "elements/common.h"
#include <uxtheme.h>
#include <vssym32.h>
#include <wctype.h>

#define ROW_TEXT 512

/* A row as Windows keeps it. */
typedef struct {
    MENUITEMINFOW info;
    wchar_t text[ROW_TEXT];
    wchar_t* keys; /* what follows a tab, or NULL */
} Row;

/* The sizes of a popup's rows in pixels, near those of Windows. */
typedef struct {
    int check; /* the square of a check mark or an icon */
    int left;  /* before it */
    int gap;   /* after it, and before the keys */
    int right;
    int pad; /* above and below */
} Sizes;

/* The popup that opened last. A row that is measured does not tell its menu. */
static HMENU g_popup = NULL;

static BOOL read_row(HMENU menu, UINT at, Row* row) {
    ZeroMemory(&row->info, sizeof(row->info));
    row->text[0] = L'\0';
    row->info.cbSize = sizeof(row->info);
    row->info.fMask = MIIM_FTYPE | MIIM_STATE | MIIM_ID | MIIM_SUBMENU | MIIM_STRING;
    row->info.dwTypeData = row->text;
    row->info.cch = ROW_TEXT;
    if (!GetMenuItemInfoW(menu, at, TRUE, &row->info)) return FALSE;
    row->keys = wcschr(row->text, L'\t');
    if (row->keys) *row->keys++ = L'\0';
    return TRUE;
}

/* The row told by the id in a message, which is a submenu's handle for a row that opens one. */
static BOOL find_row(HMENU menu, UINT id, Row* row) {
    int count = GetMenuItemCount(menu);
    for (int i = 0; i < count; i++) {
        HMENU child = GetSubMenu(menu, i);
        UINT own = child ? (UINT)(UINT_PTR)child : GetMenuItemID(menu, i);
        if (own == id) return read_row(menu, (UINT)i, row);
    }
    return FALSE;
}

static void set_drawn(HMENU menu, UINT at, BOOL drawn) {
    MENUITEMINFOW info = {0};
    info.cbSize = sizeof(info);
    info.fMask = MIIM_FTYPE;
    if (!GetMenuItemInfoW(menu, at, TRUE, &info)) return;
    if (!drawn && !(info.fType & MFT_OWNERDRAW)) return;
    HBITMAP bitmap = ng_windows_menu_bitmap(menu, at, TRUE);
    /* a row is measured again only when it changes */
    info.fMask = MIIM_FTYPE | MIIM_DATA | MIIM_BITMAP;
    info.fType &= ~(UINT)MFT_OWNERDRAW;
    info.hbmpItem = bitmap;
    SetMenuItemInfoW(menu, at, TRUE, &info);
    if (!drawn) return;
    info.fType |= MFT_OWNERDRAW;
    info.dwItemData = (ULONG_PTR)bitmap;
    info.hbmpItem = NULL;
    SetMenuItemInfoW(menu, at, TRUE, &info);
}

HBITMAP ng_windows_menu_bitmap(HMENU menu, UINT item, BOOL by_position) {
    MENUITEMINFOW info = {0};
    info.cbSize = sizeof(info);
    info.fMask = MIIM_FTYPE | MIIM_DATA | MIIM_BITMAP;
    if (!GetMenuItemInfoW(menu, item, by_position, &info)) return NULL;
    return info.fType & MFT_OWNERDRAW ? (HBITMAP)info.dwItemData : info.hbmpItem;
}

BOOL ng_windows_menu_set_bitmap(HMENU menu, UINT item, HBITMAP bitmap) {
    MENUITEMINFOW info = {0};
    info.cbSize = sizeof(info);
    info.fMask = MIIM_FTYPE;
    if (!GetMenuItemInfoW(menu, item, FALSE, &info)) return FALSE;
    if (info.fType & MFT_OWNERDRAW) {
        info.fMask = MIIM_DATA;
        info.dwItemData = (ULONG_PTR)bitmap;
    } else {
        info.fMask = MIIM_BITMAP;
        info.hbmpItem = bitmap;
    }
    return SetMenuItemInfoW(menu, item, FALSE, &info);
}

void ng_windows_menu_use_font(HMENU menu) {
    BOOL drawn = ng_windows_has_native_font();
    int count = GetMenuItemCount(menu);
    for (int i = 0; i < count; i++) set_drawn(menu, (UINT)i, drawn);
}

void ng_windows_menu_use_font_last(HMENU menu) {
    int count = GetMenuItemCount(menu);
    if (count > 0 && ng_windows_has_native_font()) set_drawn(menu, (UINT)(count - 1), TRUE);
}

static HTHEME menu_theme(HWND hwnd) {
    /* what Windows draws its own with; one it does not have becomes the plain Menu */
    static const wchar_t* NAME = L"ImmersiveStart::Menu";
    typedef HTHEME(WINAPI * ForDpi)(HWND, LPCWSTR, UINT);
    HMODULE uxtheme = GetModuleHandleW(L"uxtheme.dll");
    ForDpi for_dpi = uxtheme ? (ForDpi)GetProcAddress(uxtheme, "OpenThemeDataForDpi") : NULL;
    return for_dpi ? for_dpi(hwnd, NAME, ng_windows_dpi(hwnd)) : OpenThemeData(hwnd, NAME);
}

/* What is behind the titles of a bar. */
static HBRUSH bar_brush(HWND hwnd) {
    HTHEME theme = menu_theme(hwnd);
    if (!theme) return NULL;
    static HBRUSH brush = NULL;
    static COLORREF made = 0;
    HDC screen = GetDC(NULL);
    HDC dc = CreateCompatibleDC(screen);
    HBITMAP bits = CreateCompatibleBitmap(screen, 8, 8);
    HGDIOBJ old = SelectObject(dc, bits);
    RECT all = {0, 0, 8, 8};
    DrawThemeBackground(theme, dc, MENU_BARBACKGROUND, MB_ACTIVE, &all, NULL);
    COLORREF color = GetPixel(dc, 4, 4);
    SelectObject(dc, old);
    DeleteObject(bits);
    DeleteDC(dc);
    ReleaseDC(NULL, screen);
    CloseThemeData(theme);
    /* a bar may hold the last one, so another is made only for another color */
    if (!brush || color != made) brush = CreateSolidBrush(color);
    made = color;
    return brush;
}

void ng_windows_menu_use_font_bar(HWND hwnd, HMENU bar) {
    ng_windows_menu_use_font(bar);
    MENUINFO info = {0};
    info.cbSize = sizeof(info);
    info.fMask = MIM_BACKGROUND;
    info.hbrBack = ng_windows_has_native_font() ? bar_brush(hwnd) : NULL;
    SetMenuInfo(bar, &info);
}

void ng_windows_menu_refont(HWND hwnd) {
    NGWindow* w = ng_windows_window_state(hwnd);
    if (w && w->hidden_menu && IsMenu(w->hidden_menu)) ng_windows_menu_use_font_bar(hwnd, w->hidden_menu);
    if (w && w->fullscreen_menu && IsMenu(w->fullscreen_menu)) ng_windows_menu_use_font_bar(hwnd, w->fullscreen_menu);
    HMENU bar = GetMenu(hwnd);
    if (!bar) return;
    ng_windows_menu_use_font_bar(hwnd, bar);
    DrawMenuBar(hwnd);
}

static Sizes sizes_of(HWND hwnd) {
    Sizes sizes = {
        .check = ng_windows_px(hwnd, 16),
        .left = ng_windows_px(hwnd, 6),
        .gap = ng_windows_px(hwnd, 12),
        .right = ng_windows_px(hwnd, 24),
        .pad = ng_windows_px(hwnd, 3),
    };
    return sizes;
}

static SIZE text_size(HDC dc, const wchar_t* text) {
    RECT rect = {0};
    DrawTextW(dc, text, -1, &rect, DT_SINGLELINE | DT_CALCRECT);
    SIZE size = {rect.right, rect.bottom};
    return size;
}

/* The font of the titles. The bar's height is fixed, so a larger font is made to fit. Delete it. */
static HFONT title_font(HWND hwnd, HDC dc) {
    LOGFONTW font;
    GetObjectW(ng_windows_ui_font(hwnd), sizeof(font), &font);
    HGDIOBJ old = SelectObject(dc, ng_windows_ui_font(hwnd));
    TEXTMETRICW metrics;
    GetTextMetricsW(dc, &metrics);
    SelectObject(dc, old);
    int room = ng_windows_px(hwnd, 19);
    if (metrics.tmHeight > room) font.lfHeight = MulDiv(font.lfHeight, room, metrics.tmHeight);
    return CreateFontIndirectW(&font);
}

static BOOL is_bar(HWND hwnd, HMENU menu) {
    return GetMenu(hwnd) == menu;
}

static void measure(HWND hwnd, MEASUREITEMSTRUCT* item) {
    HMENU menu = g_popup;
    Row row;
    if (!find_row(menu, item->itemID, &row)) {
        menu = GetMenu(hwnd);
        if (!find_row(menu, item->itemID, &row)) return;
    }
    Sizes sizes = sizes_of(hwnd);
    if (row.info.fType & MFT_SEPARATOR) {
        item->itemWidth = 0;
        item->itemHeight = (UINT)(sizes.pad * 2 + 1);
        return;
    }
    HDC dc = GetDC(hwnd);
    if (is_bar(hwnd, menu)) {
        /* Windows adds its own room on both sides */
        HFONT font = title_font(hwnd, dc);
        HGDIOBJ old = SelectObject(dc, font);
        SIZE text = text_size(dc, row.text);
        item->itemWidth = (UINT)text.cx;
        item->itemHeight = (UINT)text.cy;
        SelectObject(dc, old);
        DeleteObject(font);
    } else {
        HGDIOBJ old = SelectObject(dc, ng_windows_ui_font(hwnd));
        SIZE text = text_size(dc, row.text);
        int width = text.cx;
        if (row.keys) width += text_size(dc, row.keys).cx + sizes.gap * 2;
        width += sizes.left + sizes.check + sizes.gap + sizes.right;
        /* Windows adds the width of a check mark */
        width -= LOWORD(GetMenuCheckMarkDimensions());
        int tall = text.cy > sizes.check ? text.cy : sizes.check;
        item->itemWidth = (UINT)width;
        item->itemHeight = (UINT)(tall + sizes.pad * 2);
        SelectObject(dc, old);
    }
    ReleaseDC(hwnd, dc);
}

static void draw_text(HDC dc, const wchar_t* text, RECT rect, COLORREF color, UINT flags) {
    SetTextColor(dc, color);
    DrawTextW(dc, text, -1, &rect, DT_SINGLELINE | DT_VCENTER | flags);
}

static COLORREF text_color(HTHEME theme, int part, int state, BOOL grey, BOOL hot) {
    COLORREF color;
    if (theme && SUCCEEDED(GetThemeColor(theme, part, state, TMT_TEXTCOLOR, &color))) return color;
    return GetSysColor(grey ? COLOR_GRAYTEXT : hot ? COLOR_HIGHLIGHTTEXT : COLOR_MENUTEXT);
}

static void draw_title(HTHEME theme, const DRAWITEMSTRUCT* item, const Row* row) {
    BOOL grey = (item->itemState & (ODS_GRAYED | ODS_DISABLED | ODS_INACTIVE)) != 0;
    BOOL pushed = (item->itemState & ODS_SELECTED) != 0;
    BOOL hot = (item->itemState & ODS_HOTLIGHT) != 0;
    int state = (pushed ? MBI_PUSHED : hot ? MBI_HOT : MBI_NORMAL) + (grey ? 3 : 0);
    if (theme) {
        int bar = item->itemState & ODS_INACTIVE ? MB_INACTIVE : MB_ACTIVE;
        DrawThemeBackground(theme, item->hDC, MENU_BARBACKGROUND, bar, &item->rcItem, NULL);
        DrawThemeBackground(theme, item->hDC, MENU_BARITEM, state, &item->rcItem, NULL);
    } else {
        FillRect(item->hDC, &item->rcItem, GetSysColorBrush(pushed || hot ? COLOR_HIGHLIGHT : COLOR_MENUBAR));
    }
    COLORREF color = text_color(theme, MENU_BARITEM, state, grey, pushed || hot);
    UINT prefix = item->itemState & ODS_NOACCEL ? DT_HIDEPREFIX : 0;
    draw_text(item->hDC, row->text, item->rcItem, color, DT_CENTER | prefix);
}

/* The picture of a row, or its check mark, in the square at its start. */
static void draw_mark(HTHEME theme, HDC dc, const Row* row, HBITMAP icon, RECT box, BOOL grey) {
    int size = box.right - box.left;
    BITMAP bits;
    if (icon && GetObjectW(icon, sizeof(bits), &bits)) {
        HDC from = CreateCompatibleDC(dc);
        HGDIOBJ old = SelectObject(from, icon);
        BLENDFUNCTION blend = {AC_SRC_OVER, 0, grey ? 128 : 255, AC_SRC_ALPHA};
        AlphaBlend(dc, box.left + (size - bits.bmWidth) / 2, box.top + (size - bits.bmHeight) / 2,
            bits.bmWidth, bits.bmHeight, from, 0, 0, bits.bmWidth, bits.bmHeight, blend);
        SelectObject(from, old);
        DeleteDC(from);
        return;
    }
    if (!(row->info.fState & MFS_CHECKED)) return;
    BOOL radio = (row->info.fType & MFT_RADIOCHECK) != 0;
    if (theme) {
        int state = (radio ? MC_BULLETNORMAL : MC_CHECKMARKNORMAL) + (grey ? 1 : 0);
        DrawThemeBackground(theme, dc, MENU_POPUPCHECKBACKGROUND, grey ? MCB_DISABLED : MCB_NORMAL, &box, NULL);
        DrawThemeBackground(theme, dc, MENU_POPUPCHECK, state, &box, NULL);
        return;
    }
    /* black on white, so the white is left out */
    HDC from = CreateCompatibleDC(dc);
    HBITMAP mark = CreateBitmap(size, size, 1, 1, NULL);
    HGDIOBJ old = SelectObject(from, mark);
    RECT all = {0, 0, size, size};
    DrawFrameControl(from, &all, DFC_MENU, radio ? DFCS_MENUBULLET : DFCS_MENUCHECK);
    BitBlt(dc, box.left, box.top, size, size, from, 0, 0, SRCAND);
    SelectObject(from, old);
    DeleteObject(mark);
    DeleteDC(from);
}

static void draw_row(HWND hwnd, HTHEME theme, const DRAWITEMSTRUCT* item, const Row* row) {
    HDC dc = item->hDC;
    RECT rect = item->rcItem;
    Sizes sizes = sizes_of(hwnd);
    BOOL grey = (item->itemState & (ODS_GRAYED | ODS_DISABLED)) != 0;
    BOOL hot = (item->itemState & ODS_SELECTED) != 0;
    BOOL separator = (row->info.fType & MFT_SEPARATOR) != 0;
    int state = (hot ? MPI_HOT : MPI_NORMAL) + (grey ? 2 : 0);
    if (theme) {
        DrawThemeBackground(theme, dc, MENU_POPUPBACKGROUND, 0, &rect, NULL);
        if (!separator) DrawThemeBackground(theme, dc, MENU_POPUPITEM, state, &rect, NULL);
    } else {
        FillRect(dc, &rect, GetSysColorBrush(hot && !separator ? COLOR_HIGHLIGHT : COLOR_MENU));
    }
    if (separator) {
        int middle = (rect.top + rect.bottom) / 2;
        RECT line = {rect.left + sizes.left, middle, rect.right - sizes.left, middle + 1};
        FillRect(dc, &line, GetSysColorBrush(COLOR_3DLIGHT));
        return;
    }
    RECT box = {rect.left + sizes.left, (rect.top + rect.bottom - sizes.check) / 2, 0, 0};
    box.right = box.left + sizes.check;
    box.bottom = box.top + sizes.check;
    draw_mark(theme, dc, row, (HBITMAP)item->itemData, box, grey);
    COLORREF color = text_color(theme, MENU_POPUPITEM, state, grey, hot);
    rect.left = box.right + sizes.gap;
    rect.right -= sizes.right;
    draw_text(dc, row->text, rect, color, item->itemState & ODS_NOACCEL ? DT_HIDEPREFIX : 0);
    if (row->keys) draw_text(dc, row->keys, rect, color, DT_RIGHT | DT_NOPREFIX);
    if (row->info.hSubMenu && theme) {
        OffsetRect(&box, item->rcItem.right - sizes.pad - box.right, 0);
        DrawThemeBackground(theme, dc, MENU_POPUPSUBMENU, grey ? MSM_DISABLED : MSM_NORMAL, &box, NULL);
    }
}

static void draw(HWND hwnd, const DRAWITEMSTRUCT* item) {
    HMENU menu = (HMENU)item->hwndItem;
    Row row;
    if (!find_row(menu, item->itemID, &row)) return;
    HTHEME theme = menu_theme(hwnd);
    int saved = SaveDC(item->hDC);
    SetBkMode(item->hDC, TRANSPARENT);
    HFONT titles = is_bar(hwnd, menu) ? title_font(hwnd, item->hDC) : NULL;
    SelectObject(item->hDC, titles ? titles : ng_windows_ui_font(hwnd));
    if (titles) draw_title(theme, item, &row);
    else draw_row(hwnd, theme, item, &row);
    RestoreDC(item->hDC, saved);
    if (titles) DeleteObject(titles);
    /* else Windows draws its own arrow over the one here */
    if (theme && row.info.hSubMenu) ExcludeClipRect(item->hDC, item->rcItem.left, item->rcItem.top, item->rcItem.right, item->rcItem.bottom);
    if (theme) CloseThemeData(theme);
}

BOOL ng_windows_menu_access_key(const wchar_t* text, wchar_t* key) {
    for (const wchar_t* p = text; *p; p++) {
        if (*p != L'&') continue;
        if (p[1] == L'&') {
            p++;
            continue;
        }
        if (!p[1]) return FALSE;
        *key = p[1];
        return TRUE;
    }
    return FALSE;
}

/* The row whose key is `key`: it runs when it is the only one, else the next one is picked. */
static BOOL key_row(HMENU menu, wchar_t key, LRESULT* result) {
    int count = GetMenuItemCount(menu);
    int first = -1, next = -1, found = 0;
    BOOL after = FALSE;
    for (int i = 0; i < count; i++) {
        Row row;
        wchar_t own;
        if (!read_row(menu, (UINT)i, &row)) continue;
        if (ng_windows_menu_access_key(row.text, &own) && towupper(own) == towupper(key)) {
            found++;
            if (first < 0) first = i;
            if (after && next < 0) next = i;
        }
        after |= (row.info.fState & MFS_HILITE) != 0;
    }
    if (!found) return FALSE;
    *result = MAKELRESULT(next >= 0 ? next : first, found == 1 ? MNC_EXECUTE : MNC_SELECT);
    return TRUE;
}

BOOL ng_windows_menu_font_message(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam, LRESULT* result) {
    switch (msg) {
        case WM_INITMENUPOPUP:
            /* the menu of the title bar is the system's */
            if (HIWORD(lParam)) return FALSE;
            g_popup = (HMENU)wParam;
            ng_windows_menu_use_font(g_popup);
            return FALSE;
        case WM_MEASUREITEM: {
            MEASUREITEMSTRUCT* item = (MEASUREITEMSTRUCT*)lParam;
            if (item->CtlType != ODT_MENU) return FALSE;
            measure(hwnd, item);
            *result = TRUE;
            return TRUE;
        }
        case WM_DRAWITEM: {
            const DRAWITEMSTRUCT* item = (const DRAWITEMSTRUCT*)lParam;
            if (item->CtlType != ODT_MENU) return FALSE;
            draw(hwnd, item);
            *result = TRUE;
            return TRUE;
        }
        case WM_MENUCHAR:
            return ng_windows_has_native_font() && !(HIWORD(wParam) & MF_SYSMENU)
                && key_row((HMENU)lParam, (wchar_t)LOWORD(wParam), result);
        default:
            return FALSE;
    }
}
