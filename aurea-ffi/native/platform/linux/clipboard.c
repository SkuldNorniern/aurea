#include "clipboard.h"
#include "common/errors.h"
#include "common/clipboard.h"
#include <gtk/gtk.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    size_t count;
    NGClipboardEntry* entries;
} ClipboardPayload;

static void clear_payload(GtkClipboard* clipboard, gpointer user_data) {
    (void)clipboard;
    ClipboardPayload* payload = (ClipboardPayload*)user_data;
    for (size_t i = 0; i < payload->count; ++i) {
        free((void*)payload->entries[i].format);
        free((void*)payload->entries[i].data);
    }
    free(payload->entries); free(payload);
}
static void get_payload(GtkClipboard* clipboard, GtkSelectionData* selection, guint info, gpointer user_data) {
    (void)clipboard;
    ClipboardPayload* payload = (ClipboardPayload*)user_data;
    if (info >= payload->count) return;
    const NGClipboardEntry* item = &payload->entries[info];
    gtk_selection_data_set(selection, gtk_selection_data_get_target(selection), 8, item->data, (gint)item->len);
}

/* `text/plain` goes out as both UTF-8 text targets. */
static const char* const TEXT_TARGETS[] = { "UTF8_STRING", "text/plain;charset=utf-8" };
#define TEXT_TARGET_COUNT 2

static int is_text_plain(const char* format) {
    return format && !strcmp(format, "text/plain");
}

int ng_linux_clipboard_write(const NGClipboardEntry* entries, size_t count) {
    if (!gdk_display_get_default()) return NG_ERROR_PLATFORM_SPECIFIC;
    if (!count) { gtk_clipboard_clear(gtk_clipboard_get(GDK_SELECTION_CLIPBOARD)); return NG_SUCCESS; }
    if (count > G_MAXINT / TEXT_TARGET_COUNT || count > SIZE_MAX / TEXT_TARGET_COUNT / sizeof(NGClipboardEntry)
        || count > SIZE_MAX / TEXT_TARGET_COUNT / sizeof(GtkTargetEntry))
        return NG_ERROR_INVALID_PARAMETER;
    size_t total = 0;
    for (size_t i = 0; i < count; ++i) total += is_text_plain(entries[i].format) ? TEXT_TARGET_COUNT : 1;
    ClipboardPayload* payload = (ClipboardPayload*)calloc(1, sizeof(*payload));
    if (!payload) return NG_ERROR_PLATFORM_SPECIFIC;
    payload->entries = (NGClipboardEntry*)calloc(total, sizeof(NGClipboardEntry));
    GtkTargetEntry* targets = (GtkTargetEntry*)calloc(total, sizeof(GtkTargetEntry));
    if (!payload->entries || !targets) { free(targets); clear_payload(NULL, payload); return NG_ERROR_PLATFORM_SPECIFIC; }
    payload->count = total;
    int result = NG_SUCCESS;
    size_t at = 0;
    for (size_t i = 0; i < count && !result; ++i) {
        if (!entries[i].format || entries[i].len > G_MAXINT || (entries[i].len && !entries[i].data)) {
            result = NG_ERROR_INVALID_PARAMETER; break;
        }
        size_t names = is_text_plain(entries[i].format) ? TEXT_TARGET_COUNT : 1;
        for (size_t n = 0; n < names; ++n, ++at) {
            const char* wanted = names == 1 ? entries[i].format : TEXT_TARGETS[n];
            for (size_t k = 0; k < at; ++k)
                if (!strcmp(payload->entries[k].format, wanted)) result = NG_ERROR_INVALID_PARAMETER;
            if (result) break;
            char* name = strdup(wanted);
            unsigned char* bytes = (unsigned char*)malloc(entries[i].len ? entries[i].len : 1);
            payload->entries[at].format = name;
            payload->entries[at].data = bytes;
            payload->entries[at].len = entries[i].len;
            if (!name || !bytes) { result = NG_ERROR_PLATFORM_SPECIFIC; break; }
            if (entries[i].len) memcpy(bytes, entries[i].data, entries[i].len);
            targets[at].target = name; targets[at].info = (guint)at;
        }
    }
    GtkClipboard* clipboard = gtk_clipboard_get(GDK_SELECTION_CLIPBOARD);
    if (!result && !gtk_clipboard_set_with_data(clipboard, targets, (guint)total, get_payload, clear_payload, payload))
        result = NG_ERROR_PLATFORM_SPECIFIC;
    if (result) clear_payload(NULL, payload);
    else gtk_clipboard_set_can_store(clipboard, targets, (gint)total);
    free(targets);
    return result;
}

static int read_target(const char* format, size_t max_bytes, unsigned char** data, size_t* len) {
    GtkClipboard* clipboard = gtk_clipboard_get(GDK_SELECTION_CLIPBOARD);
    GtkSelectionData* selection = gtk_clipboard_wait_for_contents(clipboard, gdk_atom_intern(format, FALSE));
    if (!selection) return NG_SUCCESS;
    gint size = gtk_selection_data_get_length(selection);
    int result = NG_SUCCESS;
    if (size >= 0) {
        if ((size_t)size > max_bytes) result = NG_ERROR_LIMIT_EXCEEDED;
        else {
            unsigned char* copy = (unsigned char*)malloc(size ? (size_t)size : 1);
            if (!copy) result = NG_ERROR_PLATFORM_SPECIFIC;
            else {
                if (size) memcpy(copy, gtk_selection_data_get_data(selection), (size_t)size);
                *data = copy; *len = (size_t)size;
            }
        }
    }
    gtk_selection_data_free(selection);
    return result;
}

int ng_linux_clipboard_read(const char* format, size_t max_bytes, unsigned char** data, size_t* len) {
    if (!format || !data || !len) return NG_ERROR_INVALID_PARAMETER;
    if (!gdk_display_get_default()) return NG_ERROR_PLATFORM_SPECIFIC;
    if (!is_text_plain(format)) return read_target(format, max_bytes, data, len);
    *data = NULL;
    for (size_t i = 0; i < TEXT_TARGET_COUNT && !*data; ++i) {
        int result = read_target(TEXT_TARGETS[i], max_bytes, data, len);
        if (result) return result;
    }
    return NG_SUCCESS;
}

int ng_linux_clipboard_formats(size_t max_bytes, unsigned char** data, size_t* len) {
    if (!gdk_display_get_default()) return NG_ERROR_PLATFORM_SPECIFIC;
    GdkAtom* atoms = NULL; gint count = 0;
    if (!gtk_clipboard_wait_for_targets(gtk_clipboard_get(GDK_SELECTION_CLIPBOARD), &atoms, &count))
        return NG_SUCCESS;
    int result = NG_SUCCESS;
    for (gint i = 0; !result && i < count; ++i) {
        char* name = gdk_atom_name(atoms[i]);
        if (name) { result = ng_clipboard_append(data, len, name, max_bytes); g_free(name); }
    }
    g_free(atoms);
    return result;
}

int ng_linux_get_clipboard_text(char** text) {
    GtkClipboard* cb = gtk_clipboard_get(GDK_SELECTION_CLIPBOARD);
    *text = cb ? gtk_clipboard_wait_for_text(cb) : NULL;
    return NG_SUCCESS;
}

void ng_linux_free_clipboard_text(char* text) {
    g_free(text);
}

int ng_linux_set_clipboard_text(const char* text) {
    if (!text) return NG_ERROR_INVALID_PARAMETER;
    GtkClipboard* cb = gtk_clipboard_get(GDK_SELECTION_CLIPBOARD);
    if (!cb) return NG_ERROR_PLATFORM_SPECIFIC;
    gtk_clipboard_set_text(cb, text, -1);
    return NG_SUCCESS;
}
