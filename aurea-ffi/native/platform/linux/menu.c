#include "menu.h"
#include "window.h"
#include "window_state.h"
#include "common/shortcuts.h"
#include "common/menu_table.h"
#include "common/errors.h"
#include "common/input.h"
#include "common/rust_callbacks.h"
#include <gtk/gtk.h>
#include <string.h>

/* An item carries its id under "menu-id"; "aurea-item" marks it as one (id 0 is NULL data). */
#define MENU_ID_KEY "menu-id"
#define MENU_ITEM_KEY "aurea-item"
/* Once an item has an icon, badge or shortcut, they and its label sit in a row box under MENU_ROW_KEY. */
#define MENU_ROW_KEY "aurea-row"
#define MENU_TEXT_KEY "aurea-text"
#define MENU_ICON_KEY "aurea-icon"
#define MENU_BADGE_KEY "aurea-badge"
#define MENU_SHORTCUT_KEY "aurea-shortcut"
#define MENU_PAD_KEY "aurea-pad"
/* Set on a window whose menu bar is hidden. */
#define MENU_HIDDEN_KEY "aurea-menu-hidden"

static void menu_destroyed(GtkWidget* menu, gpointer data) {
    (void)data;
    ng_menu_table_forget_menu(menu);
}

static void register_menu_root(GtkWidget* menu, GtkWidget* root) {
    if (!menu) return;
    ng_menu_table_set_root(menu, root);
    g_signal_connect(menu, "destroy", G_CALLBACK(menu_destroyed), NULL);
}

static void menu_item_activated(GtkMenuItem* item, gpointer data) {
    (void)data;
    ng_invoke_menu_callback(GPOINTER_TO_UINT(g_object_get_data(G_OBJECT(item), MENU_ID_KEY)));
}

static void attach_item(GtkWidget* item, unsigned int id) {
    g_object_set_data(G_OBJECT(item), MENU_ID_KEY, GUINT_TO_POINTER(id));
    g_object_set_data(G_OBJECT(item), MENU_ITEM_KEY, GINT_TO_POINTER(1));
    g_signal_connect(item, "activate", G_CALLBACK(menu_item_activated), NULL);
}

/* The item's id, or false when `child` is not an item. */
static gboolean item_id_of(GtkWidget* child, unsigned int* id) {
    if (!g_object_get_data(G_OBJECT(child), MENU_ITEM_KEY)) return FALSE;
    *id = GPOINTER_TO_UINT(g_object_get_data(G_OBJECT(child), MENU_ID_KEY));
    return TRUE;
}

static GtkWidget* item_with_id(GtkWidget* menu, unsigned int id) {
    if (!GTK_IS_MENU_SHELL(menu)) return NULL;
    GtkWidget* found = NULL;
    GList* children = gtk_container_get_children(GTK_CONTAINER(menu));
    for (GList* l = children; l && !found; l = l->next) {
        unsigned int child_id = 0;
        if (item_id_of(GTK_WIDGET(l->data), &child_id) && child_id == id) found = GTK_WIDGET(l->data);
    }
    g_list_free(children);
    return found;
}

/* The label GTK shows for a menu title: the text before a tab, with `&` marking a mnemonic. */
static char* menu_label(const char* title) {
    const char* tab = strchr(title, '\t');
    const char* end = tab ? tab : title + strlen(title);
    GString* out = g_string_sized_new((gsize)(end - title) + 8);
    for (const char* p = title; p < end; p++) {
        if (*p == '&') {
            if (p + 1 < end && p[1] == '&') {
                g_string_append_c(out, '&');
                p++;
            } else if (p + 1 < end) {
                g_string_append_c(out, '_');
            }
        } else if (*p == '_') {
            g_string_append(out, "__");
        } else {
            g_string_append_c(out, *p);
        }
    }
    return g_string_free(out, FALSE);
}

/* The item's row: its label moved into a box, so an icon and a badge can sit beside it. */
static GtkWidget* item_row(GtkWidget* item) {
    GtkWidget* row = g_object_get_data(G_OBJECT(item), MENU_ROW_KEY);
    if (row) return row;
    GtkWidget* text = gtk_bin_get_child(GTK_BIN(item));
    row = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 6);
    g_object_ref(text);
    gtk_container_remove(GTK_CONTAINER(item), text);
    gtk_box_pack_start(GTK_BOX(row), text, TRUE, TRUE, 0);
    g_object_unref(text);
    gtk_container_add(GTK_CONTAINER(item), row);
    g_object_set_data(G_OBJECT(item), MENU_ROW_KEY, row);
    g_object_set_data(G_OBJECT(item), MENU_TEXT_KEY, text);
    return row;
}

/* In a menu where some row has an icon, the others get an empty one, so every text starts in one
   column. A row's own icon or the last icon gone takes it away again. */
static void align_rows(GtkWidget* menu) {
    if (!menu || !GTK_IS_MENU_SHELL(menu)) return;
    GList* rows = gtk_container_get_children(GTK_CONTAINER(menu));
    gboolean icons = FALSE;
    for (GList* l = rows; l; l = l->next) {
        if (g_object_get_data(G_OBJECT(l->data), MENU_ICON_KEY)) icons = TRUE;
    }
    gint side = 0, unused = 0;
    gtk_icon_size_lookup(GTK_ICON_SIZE_MENU, &side, &unused);
    for (GList* l = rows; l; l = l->next) {
        GtkWidget* item = GTK_WIDGET(l->data);
        if (!GTK_IS_MENU_ITEM(item) || GTK_IS_SEPARATOR_MENU_ITEM(item)) continue;
        GtkWidget* pad = g_object_get_data(G_OBJECT(item), MENU_PAD_KEY);
        gboolean wanted = icons && !g_object_get_data(G_OBJECT(item), MENU_ICON_KEY);
        if (pad && !wanted) {
            gtk_widget_destroy(pad);
            g_object_set_data(G_OBJECT(item), MENU_PAD_KEY, NULL);
        } else if (!pad && wanted) {
            GtkWidget* row = item_row(item);
            pad = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 0);
            gtk_widget_set_size_request(pad, side, -1);
            gtk_box_pack_start(GTK_BOX(row), pad, FALSE, FALSE, 0);
            gtk_box_reorder_child(GTK_BOX(row), pad, 0);
            gtk_widget_show_all(row);
            g_object_set_data(G_OBJECT(item), MENU_PAD_KEY, pad);
        }
    }
    g_list_free(rows);
}

/* The text after a title's tab, as Windows and macOS show it: a dim label at the row's end, after
   the badge. An empty one clears it. */
static void set_shortcut(GtkWidget* item, const char* title) {
    GtkWidget* old = g_object_get_data(G_OBJECT(item), MENU_SHORTCUT_KEY);
    if (old) gtk_widget_destroy(old);
    g_object_set_data(G_OBJECT(item), MENU_SHORTCUT_KEY, NULL);
    const char* tab = strchr(title, '\t');
    if (!tab || !tab[1]) return;

    GtkWidget* row = item_row(item);
    GtkWidget* shortcut = gtk_label_new(tab + 1);
    gtk_style_context_add_class(gtk_widget_get_style_context(shortcut), "dim-label");
    gtk_widget_set_margin_start(shortcut, 18);
    gtk_box_pack_end(GTK_BOX(row), shortcut, FALSE, FALSE, 0);
    /* first of the end-packed, so rightmost */
    gtk_box_reorder_child(GTK_BOX(row), shortcut, 0);
    gtk_widget_show_all(row);
    g_object_set_data(G_OBJECT(item), MENU_SHORTCUT_KEY, shortcut);
}

NGMenuHandle ng_linux_create_menu(void) {
    GtkWidget* menubar = gtk_menu_bar_new();
    g_object_ref_sink(menubar);
    register_menu_root(menubar, menubar);
    return (NGMenuHandle)menubar;
}

void ng_linux_destroy_menu(NGMenuHandle handle) {
    if (!handle || !GTK_IS_MENU_SHELL(handle)) return;
    gtk_widget_destroy((GtkWidget*)handle);
    g_object_unref(handle);
}

int ng_linux_attach_menu(NGHandle window, NGMenuHandle menu) {
    if (!window || !GTK_IS_WINDOW(window) || !menu || !GTK_IS_MENU_SHELL(menu)) return NG_ERROR_INVALID_HANDLE;

    GtkWidget* vbox = (GtkWidget*)ng_linux_window_get_content_view(window);
    if (!vbox) return NG_ERROR_PLATFORM_SPECIFIC;

    GtkWidget* menu_widget = (GtkWidget*)menu;
    GtkWidget* parent = gtk_widget_get_parent(menu_widget);
    if (parent && parent != vbox) {
        GtkWidget* old_window = gtk_widget_get_toplevel(parent);
        if (GTK_IS_WINDOW(old_window)) ng_menu_table_bind_window(old_window, NULL);
        g_object_ref(menu_widget);
        gtk_container_remove(GTK_CONTAINER(parent), menu_widget);
        gtk_box_pack_start(GTK_BOX(vbox), menu_widget, FALSE, FALSE, 0);
        g_object_unref(menu_widget);
    } else if (!parent) {
        gtk_box_pack_start(GTK_BOX(vbox), menu_widget, FALSE, FALSE, 0);
    }

    gtk_box_reorder_child(GTK_BOX(vbox), menu_widget, 0);
    ng_menu_table_bind_window(window, ng_menu_table_root(menu_widget));
    gtk_widget_show_all((GtkWidget*)window);
    /* show_all brought back a bar hidden on request */
    if (g_object_get_data(G_OBJECT(window), MENU_HIDDEN_KEY)) gtk_widget_hide(menu_widget);
    return NG_SUCCESS;
}

/* The window's bar is hidden or shown; the flag also holds for a bar attached later. Shortcuts of a
   hidden bar still run, as the menu table does not depend on the widget. */
int ng_linux_window_set_menu_bar_visible(NGHandle window, int visible) {
    if (!window || !GTK_IS_WINDOW(window)) return NG_ERROR_INVALID_HANDLE;
    g_object_set_data(G_OBJECT(window), MENU_HIDDEN_KEY, visible ? NULL : GINT_TO_POINTER(1));
    GtkWidget* bar = (GtkWidget*)ng_menu_table_window_root(window);
    if (bar && GTK_IS_WIDGET(bar)) gtk_widget_set_visible(bar, visible ? TRUE : FALSE);
    return NG_SUCCESS;
}

int ng_linux_window_menu_bar_visible(NGHandle window) {
    if (!window || !GTK_IS_WINDOW(window)) return 1;
    return g_object_get_data(G_OBJECT(window), MENU_HIDDEN_KEY) ? 0 : 1;
}

/* The title of the menu item that opens `submenu`, in `parent`. */
int ng_linux_menu_set_submenu_title(NGMenuHandle parent, NGMenuHandle submenu, const char* title) {
    if (!parent || !submenu || !title || !GTK_IS_MENU_SHELL(parent)) return NG_ERROR_INVALID_PARAMETER;
    GtkWidget* item = NULL;
    GList* children = gtk_container_get_children(GTK_CONTAINER(parent));
    for (GList* l = children; l && !item; l = l->next) {
        if (GTK_IS_MENU_ITEM(l->data) && gtk_menu_item_get_submenu(GTK_MENU_ITEM(l->data)) == (GtkWidget*)submenu) {
            item = GTK_WIDGET(l->data);
        }
    }
    g_list_free(children);
    if (!item) return NG_ERROR_INVALID_PARAMETER;
    char* label = menu_label(title);
    GtkWidget* text = g_object_get_data(G_OBJECT(item), MENU_TEXT_KEY);
    if (text) {
        gtk_label_set_text_with_mnemonic(GTK_LABEL(text), label);
    } else {
        gtk_menu_item_set_use_underline(GTK_MENU_ITEM(item), TRUE);
        gtk_menu_item_set_label(GTK_MENU_ITEM(item), label);
    }
    g_free(label);
    return NG_SUCCESS;
}

NGMenuHandle ng_linux_create_submenu(NGMenuHandle parent_menu, const char* title) {
    if (!parent_menu || !GTK_IS_MENU_SHELL(parent_menu) || !title) return NULL;

    char* label = menu_label(title);
    GtkWidget* menu_item = gtk_menu_item_new_with_mnemonic(label);
    g_free(label);
    GtkWidget* submenu = gtk_menu_new();

    gtk_menu_item_set_submenu(GTK_MENU_ITEM(menu_item), submenu);
    gtk_menu_shell_append(GTK_MENU_SHELL(parent_menu), menu_item);
    gtk_widget_show_all(menu_item);
    align_rows((GtkWidget*)parent_menu);

    register_menu_root(submenu, ng_menu_table_root(parent_menu));
    return (NGMenuHandle)submenu;
}

int ng_linux_add_menu_item(NGMenuHandle menu, const char* title, unsigned int id) {
    if (!menu || !GTK_IS_MENU_SHELL(menu) || !title) return NG_ERROR_INVALID_PARAMETER;

    char* label = menu_label(title);
    GtkWidget* menu_item = gtk_menu_item_new_with_mnemonic(label);
    g_free(label);
    attach_item(menu_item, id);
    gtk_menu_shell_append(GTK_MENU_SHELL(menu), menu_item);
    gtk_widget_show(menu_item);
    set_shortcut(menu_item, title);
    align_rows((GtkWidget*)menu);
    ng_menu_table_add_shortcut(menu, title, id);
    return NG_SUCCESS;
}

int ng_linux_menu_move_last(NGMenuHandle menu, unsigned int index) {
    if (!menu || !GTK_IS_MENU(menu)) return NG_ERROR_INVALID_HANDLE;
    GList* rows = gtk_container_get_children(GTK_CONTAINER(menu));
    GList* last = g_list_last(rows);
    if (last) gtk_menu_reorder_child(GTK_MENU(menu), GTK_WIDGET(last->data), (gint)index);
    g_list_free(rows);
    return last ? NG_SUCCESS : NG_ERROR_PLATFORM_SPECIFIC;
}

int ng_linux_add_menu_separator(NGMenuHandle menu) {
    if (!menu || !GTK_IS_MENU_SHELL(menu)) return NG_ERROR_INVALID_HANDLE;
    GtkWidget* separator = gtk_separator_menu_item_new();
    gtk_menu_shell_append(GTK_MENU_SHELL(menu), separator);
    gtk_widget_show(separator);
    return NG_SUCCESS;
}

int ng_linux_handle_menu_shortcut(NGHandle window, unsigned int keycode, unsigned int modifiers) {
    void* root = ng_menu_table_window_root(window);
    if (!root) return 0;

    void* menu;
    unsigned int id;
    for (int at = 0; ng_menu_table_next_shortcut(root, keycode, modifiers, &at, &menu, &id);) {
        GtkWidget* item = item_with_id((GtkWidget*)menu, id);
        if (item && !gtk_widget_is_sensitive(item)) continue;
        ng_invoke_menu_callback(id);
        return 1;
    }
    return 0;
}

int ng_linux_add_menu_check_item(NGMenuHandle menu, const char* title, unsigned int id, int checked, int radio) {
    if (!menu || !GTK_IS_MENU_SHELL(menu) || !title) return NG_ERROR_INVALID_PARAMETER;
    char* label = menu_label(title);
    GtkWidget* item = gtk_check_menu_item_new_with_mnemonic(label);
    g_free(label);
    gtk_check_menu_item_set_draw_as_radio(GTK_CHECK_MENU_ITEM(item), radio ? TRUE : FALSE);
    gtk_check_menu_item_set_active(GTK_CHECK_MENU_ITEM(item), checked ? TRUE : FALSE);
    attach_item(item, id);
    gtk_menu_shell_append(GTK_MENU_SHELL(menu), item);
    gtk_widget_show(item);
    set_shortcut(item, title);
    align_rows((GtkWidget*)menu);
    ng_menu_table_add_shortcut(menu, title, id);
    return NG_SUCCESS;
}

int ng_linux_menu_item_set_enabled(NGMenuHandle menu, unsigned int id, int enabled) {
    GtkWidget* item = item_with_id((GtkWidget*)menu, id);
    if (!item) return NG_ERROR_INVALID_PARAMETER;
    gtk_widget_set_sensitive(item, enabled ? TRUE : FALSE);
    return NG_SUCCESS;
}

/* GTK emits activate when a check changes state; the app did not pick the row, so block it. */
int ng_linux_menu_item_set_checked(NGMenuHandle menu, unsigned int id, int checked) {
    GtkWidget* item = item_with_id((GtkWidget*)menu, id);
    if (!item || !GTK_IS_CHECK_MENU_ITEM(item)) return NG_ERROR_INVALID_PARAMETER;
    g_signal_handlers_block_by_func(item, G_CALLBACK(menu_item_activated), NULL);
    gtk_check_menu_item_set_active(GTK_CHECK_MENU_ITEM(item), checked ? TRUE : FALSE);
    g_signal_handlers_unblock_by_func(item, G_CALLBACK(menu_item_activated), NULL);
    return NG_SUCCESS;
}

int ng_linux_menu_item_set_title(NGMenuHandle menu, unsigned int id, const char* title) {
    GtkWidget* item = item_with_id((GtkWidget*)menu, id);
    if (!item || !title) return NG_ERROR_INVALID_PARAMETER;
    char* label = menu_label(title);
    GtkWidget* text = g_object_get_data(G_OBJECT(item), MENU_TEXT_KEY);
    if (text) {
        gtk_label_set_text_with_mnemonic(GTK_LABEL(text), label);
    } else {
        gtk_menu_item_set_use_underline(GTK_MENU_ITEM(item), TRUE);
        gtk_menu_item_set_label(GTK_MENU_ITEM(item), label);
    }
    g_free(label);
    set_shortcut(item, title);
    ng_menu_table_forget_item(id);
    ng_menu_table_add_shortcut(menu, title, id);
    return NG_SUCCESS;
}

/* The image is scaled to the menu icon size, keeping its shape. A zero size or NULL clears it. */
int ng_linux_menu_item_set_icon(NGMenuHandle menu, unsigned int id, unsigned int width, unsigned int height, const unsigned char* rgba) {
    GtkWidget* item = item_with_id((GtkWidget*)menu, id);
    if (!item) return NG_ERROR_INVALID_PARAMETER;
    GtkWidget* old = g_object_get_data(G_OBJECT(item), MENU_ICON_KEY);
    if (old) gtk_widget_destroy(old);
    g_object_set_data(G_OBJECT(item), MENU_ICON_KEY, NULL);
    if (!rgba || !width || !height) {
        align_rows(gtk_widget_get_parent(item));
        return NG_SUCCESS;
    }

    GdkPixbuf* pixbuf = gdk_pixbuf_new(GDK_COLORSPACE_RGB, TRUE, 8, (int)width, (int)height);
    if (!pixbuf) return NG_ERROR_PLATFORM_SPECIFIC;
    int stride = gdk_pixbuf_get_rowstride(pixbuf);
    guchar* pixels = gdk_pixbuf_get_pixels(pixbuf);
    for (unsigned int y = 0; y < height; y++) {
        memcpy(pixels + (size_t)y * stride, rgba + (size_t)y * width * 4, (size_t)width * 4);
    }

    gint side = 0, unused = 0;
    gtk_icon_size_lookup(GTK_ICON_SIZE_MENU, &side, &unused);
    double scale = width >= height ? (double)side / width : (double)side / height;
    int scaled_w = (int)(width * scale + 0.5);
    int scaled_h = (int)(height * scale + 0.5);
    if (scaled_w < 1) scaled_w = 1;
    if (scaled_h < 1) scaled_h = 1;
    GdkPixbuf* scaled = gdk_pixbuf_scale_simple(pixbuf, scaled_w, scaled_h, GDK_INTERP_BILINEAR);
    g_object_unref(pixbuf);
    if (!scaled) return NG_ERROR_PLATFORM_SPECIFIC;

    GtkWidget* row = item_row(item);
    GtkWidget* image = gtk_image_new_from_pixbuf(scaled);
    g_object_unref(scaled);
    gtk_box_pack_start(GTK_BOX(row), image, FALSE, FALSE, 0);
    gtk_box_reorder_child(GTK_BOX(row), image, 0);
    gtk_widget_show_all(row);
    g_object_set_data(G_OBJECT(item), MENU_ICON_KEY, image);
    align_rows(gtk_widget_get_parent(item));
    return NG_SUCCESS;
}

/* The badge is a dim label after the text. A NULL or empty text clears it. */
int ng_linux_menu_item_set_badge(NGMenuHandle menu, unsigned int id, const char* text) {
    GtkWidget* item = item_with_id((GtkWidget*)menu, id);
    if (!item) return NG_ERROR_INVALID_PARAMETER;
    GtkWidget* old = g_object_get_data(G_OBJECT(item), MENU_BADGE_KEY);
    if (old) gtk_widget_destroy(old);
    g_object_set_data(G_OBJECT(item), MENU_BADGE_KEY, NULL);
    if (!text || !*text) return NG_SUCCESS;

    GtkWidget* row = item_row(item);
    GtkWidget* badge = gtk_label_new(text);
    gtk_style_context_add_class(gtk_widget_get_style_context(badge), "dim-label");
    gtk_box_pack_end(GTK_BOX(row), badge, FALSE, FALSE, 0);
    gtk_widget_show_all(row);
    g_object_set_data(G_OBJECT(item), MENU_BADGE_KEY, badge);
    return NG_SUCCESS;
}

int ng_linux_menu_item_remove(NGMenuHandle menu, unsigned int id) {
    GtkWidget* item = item_with_id((GtkWidget*)menu, id);
    if (!item) return NG_ERROR_INVALID_PARAMETER;
    GtkWidget* shell = gtk_widget_get_parent(item);
    gtk_widget_destroy(item);
    ng_menu_table_forget_item(id);
    align_rows(shell);
    return NG_SUCCESS;
}

int ng_linux_menu_clear(NGMenuHandle menu) {
    if (!menu || !GTK_IS_MENU_SHELL(menu)) return NG_ERROR_INVALID_HANDLE;
    GList* children = gtk_container_get_children(GTK_CONTAINER(menu));
    for (GList* l = children; l; l = l->next) {
        GtkWidget* child = GTK_WIDGET(l->data);
        unsigned int id = 0;
        if (item_id_of(child, &id)) ng_menu_table_forget_item(id);
        gtk_widget_destroy(child);
    }
    g_list_free(children);
    return NG_SUCCESS;
}

/* A key press the menu bar takes: its shortcut ran, and the window stops there. */
int ng_linux_menu_key_press(GtkWidget* widget, GdkEventKey* event, unsigned int keycode, unsigned int mods) {
    if (!ng_linux_handle_menu_shortcut((void*)widget, keycode, mods)) return 0;
    ng_linux_window_state(widget)->menu_took_key = event->keyval;
    return 1;
}

/* A key release that ends a press the menu bar took. */
int ng_linux_menu_key_release(GtkWidget* widget, GdkEventKey* event) {
    NgLinuxWindow* w = ng_linux_window_state(widget);
    if (w->menu_took_key != 0 && w->menu_took_key == event->keyval) {
        w->menu_took_key = 0;
        return 1;
    }
    return 0;
}

void ng_linux_menu_window_destroyed(GtkWidget* widget) {
    ng_menu_table_forget_window(widget);
}
