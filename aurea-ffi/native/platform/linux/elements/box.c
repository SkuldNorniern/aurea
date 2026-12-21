#include "../elements.h"
#include "../control.h"
#include "common/errors.h"
#include "common/rust_callbacks.h"
#include <gtk/gtk.h>
#include <math.h>

static void on_destroyed(GtkWidget* widget, gpointer id) {
    (void)widget;
    ng_invoke_custom_callback(GPOINTER_TO_UINT(id));
}

int ng_linux_element_set_change_id(NGHandle element, unsigned int id) {
    if (!element || !GTK_IS_WIDGET(element)) return NG_ERROR_INVALID_HANDLE;
    GtkWidget* child = GTK_IS_BIN(element) ? gtk_bin_get_child(GTK_BIN(element)) : NULL;
    if (GTK_IS_TEXT_VIEW(child)) {
        ng_control_watch(gtk_text_view_get_buffer(GTK_TEXT_VIEW(child)), "changed", id);
        return NG_SUCCESS;
    }
    const char* signal = GTK_IS_ENTRY(element)         ? "changed"
                       : GTK_IS_TOGGLE_BUTTON(element) ? "toggled"
                       : GTK_IS_COMBO_BOX(element)     ? "changed"
                       : GTK_IS_RANGE(element)         ? "value-changed"
                                                       : NULL;
    if (!signal) return NG_ERROR_UNSUPPORTED;
    ng_control_watch(element, signal, id);
    return NG_SUCCESS;
}

int ng_linux_element_set_enabled(NGHandle element, int enabled) {
    if (!element || !GTK_IS_WIDGET(element)) return NG_ERROR_INVALID_HANDLE;
    gtk_widget_set_sensitive((GtkWidget*)element, enabled ? TRUE : FALSE);
    return NG_SUCCESS;
}

int ng_linux_element_watch_destroy(NGHandle element, unsigned int id) {
    if (!element || !GTK_IS_WIDGET(element)) return NG_ERROR_INVALID_HANDLE;
    g_signal_connect(element, "destroy", G_CALLBACK(on_destroyed), GUINT_TO_POINTER(id));
    return NG_SUCCESS;
}

int ng_linux_element_set_visible(NGHandle element, int visible) {
    if (!element || !GTK_IS_WIDGET(element)) return NG_ERROR_INVALID_HANDLE;
    gtk_widget_set_visible((GtkWidget*)element, visible ? TRUE : FALSE);
    return NG_SUCCESS;
}

int ng_linux_element_set_min_size(NGHandle element, int width, int height) {
    if (!element || !GTK_IS_WIDGET(element)) return NG_ERROR_INVALID_HANDLE;
    if (width < 0 || height < 0) return NG_ERROR_INVALID_PARAMETER;
    gtk_widget_set_size_request((GtkWidget*)element, width ? width : -1, height ? height : -1);
    return NG_SUCCESS;
}

int ng_linux_element_set_accessible_name(NGHandle element, const char* name) {
    if (!element || !GTK_IS_WIDGET(element)) return NG_ERROR_INVALID_HANDLE;
    if (!name) return NG_ERROR_INVALID_PARAMETER;
    GtkWidget* widget = (GtkWidget*)element;
    GtkWidget* inner = GTK_IS_SCROLLED_WINDOW(widget) ? gtk_bin_get_child(GTK_BIN(widget)) : NULL;
    if (inner && GTK_IS_VIEWPORT(inner)) inner = gtk_bin_get_child(GTK_BIN(inner));
    if (inner && (GTK_IS_TEXT_VIEW(inner) || GTK_IS_TREE_VIEW(inner) || GTK_IS_LIST_BOX(inner))) widget = inner;
    atk_object_set_name(gtk_widget_get_accessible(widget), name);
    return NG_SUCCESS;
}

int ng_linux_element_set_tooltip(NGHandle element, const char* text) {
    if (!element || !GTK_IS_WIDGET(element)) return NG_ERROR_INVALID_HANDLE;
    if (!text) return NG_ERROR_INVALID_PARAMETER;
    gtk_widget_set_tooltip_text((GtkWidget*)element, *text ? text : NULL);
    return NG_SUCCESS;
}

int ng_linux_box_set_spacing(NGHandle box, int spacing) {
    if (!box || !GTK_IS_BOX(box)) return NG_ERROR_INVALID_HANDLE;
    if (spacing < 0) return NG_ERROR_INVALID_PARAMETER;
    gtk_box_set_spacing(GTK_BOX(box), spacing);
    return NG_SUCCESS;
}

int ng_linux_box_set_padding(NGHandle box, int padding) {
    if (!box || !GTK_IS_BOX(box)) return NG_ERROR_INVALID_HANDLE;
    if (padding < 0) return NG_ERROR_INVALID_PARAMETER;
    gtk_container_set_border_width(GTK_CONTAINER(box), (guint)padding);
    return NG_SUCCESS;
}

/* A GtkBox that sizes like the other backends: every child gets its natural size along the
 * stack, and the room left over is shared by weight. GtkBox itself can only expand or not. */
typedef struct { GtkBox parent; } AureaStack;
typedef struct { GtkBoxClass parent; } AureaStackClass;
G_DEFINE_TYPE(AureaStack, aurea_stack, GTK_TYPE_BOX)

#define WEIGHT_KEY "aurea-stack-weight"

static float weight_of(GtkWidget* child) {
    int stored = GPOINTER_TO_INT(g_object_get_data(G_OBJECT(child), WEIGHT_KEY));
    return stored > 0 ? (float)(stored - 1) / 1000.0f : 0.0f;
}

typedef struct { int min, nat; } Extent;

static void stack_size_allocate(GtkWidget* widget, GtkAllocation* allocation) {
    gtk_widget_set_allocation(widget, allocation);
    gboolean vertical = gtk_orientable_get_orientation(GTK_ORIENTABLE(widget)) == GTK_ORIENTATION_VERTICAL;
    GList* all = gtk_container_get_children(GTK_CONTAINER(widget));
    GList* shown = NULL;
    for (GList* l = all; l; l = l->next) {
        if (gtk_widget_get_visible(l->data)) shown = g_list_append(shown, l->data);
    }
    g_list_free(all);
    guint n = g_list_length(shown);
    if (n) {
        int border = (int)gtk_container_get_border_width(GTK_CONTAINER(widget));
        int spacing = gtk_box_get_spacing(GTK_BOX(widget));
        int cross = (vertical ? allocation->width : allocation->height) - 2 * border;
        if (cross < 1) cross = 1;
        int room = (vertical ? allocation->height : allocation->width) - 2 * border - spacing * (int)(n - 1);
        Extent* ext = g_new0(Extent, n);
        float weights = 0.0f;
        int natural = 0, slack = 0, i = 0;
        for (GList* l = shown; l; l = l->next, i++) {
            GtkWidget* c = l->data;
            if (vertical) gtk_widget_get_preferred_height_for_width(c, cross, &ext[i].min, &ext[i].nat);
            else gtk_widget_get_preferred_width(c, &ext[i].min, &ext[i].nat);
            natural += ext[i].nat;
            slack += ext[i].nat - ext[i].min;
            weights += weight_of(c);
        }
        int left = room - natural;
        /* short of room, children give up their natural size down to their minimum */
        float shrink = left < 0 && slack > 0 ? fminf(1.0f, (float)-left / (float)slack) : 0.0f;
        gboolean rtl = !vertical && gtk_widget_get_direction(widget) == GTK_TEXT_DIR_RTL;
        int at = border;
        GdkRectangle clip = *allocation;
        i = 0;
        for (GList* l = shown; l; l = l->next, i++) {
            GtkWidget* c = l->data;
            float w = weight_of(c);
            int size = ext[i].nat;
            if (left > 0 && weights > 0.0f && w > 0.0f) size += (int)((float)left * w / weights);
            else if (shrink > 0.0f) size -= (int)((float)(ext[i].nat - ext[i].min) * shrink);
            if (size < 1) size = 1;
            GtkAllocation child = {0};
            if (vertical) {
                child = (GtkAllocation){allocation->x + border, allocation->y + at, cross, size};
            } else {
                int x = rtl ? allocation->width - at - size : at;
                child = (GtkAllocation){allocation->x + x, allocation->y + border, size, cross};
            }
            gtk_widget_size_allocate(c, &child);
            GdkRectangle c_clip;
            gtk_widget_get_clip(c, &c_clip);
            gdk_rectangle_union(&clip, &c_clip, &clip);
            at += size + spacing;
        }
        gtk_widget_set_clip(widget, &clip);
        g_free(ext);
    } else {
        gtk_widget_set_clip(widget, allocation);
    }
    g_list_free(shown);
}

static void draw_child(GtkWidget* child, gpointer data) {
    gpointer* args = data;
    gtk_container_propagate_draw(GTK_CONTAINER(args[0]), child, args[1]);
}

/* GtkBox draws through a gadget that only its own size_allocate sizes, which stack_size_allocate
   replaces: GTK warns on each draw. A stack has nothing to paint but its children. */
static gboolean stack_draw(GtkWidget* widget, cairo_t* cr) {
    gpointer args[2] = {widget, cr};
    gtk_container_forall(GTK_CONTAINER(widget), draw_child, args);
    return FALSE;
}

static void aurea_stack_class_init(AureaStackClass* klass) {
    GtkWidgetClass* widget = GTK_WIDGET_CLASS(klass);
    widget->size_allocate = stack_size_allocate;
    widget->draw = stack_draw;
}

static void aurea_stack_init(AureaStack* stack) {
    (void)stack;
}

NGHandle ng_linux_create_box(int is_vertical) {
    GtkOrientation orientation = is_vertical ? GTK_ORIENTATION_VERTICAL : GTK_ORIENTATION_HORIZONTAL;
    GtkWidget* box = g_object_new(aurea_stack_get_type(), "orientation", orientation, "spacing", 8, NULL);
    gtk_widget_show(box);
    return (NGHandle)box;
}

void ng_linux_box_invalidate(NGHandle box) {
    if (!box) return;
    gtk_widget_queue_draw((GtkWidget*)box);
}

/* An element that already has a parent moves here; GTK would refuse it and report success. */
int ng_linux_box_add(NGHandle box, NGHandle element, float weight) {
    if (!box || !GTK_IS_BOX(box) || !element || !GTK_IS_WIDGET(element)) return NG_ERROR_INVALID_HANDLE;
    GtkWidget* child = (GtkWidget*)element;
    g_object_ref(child);
    ng_linux_unparent(child);
    if (weight > 1e6f) weight = 1e6f;
    g_object_set_data(G_OBJECT(child), WEIGHT_KEY, GINT_TO_POINTER(weight > 0.0f ? (int)(weight * 1000.0f) + 1 : 0));
    gtk_box_pack_start(GTK_BOX(box), child, FALSE, TRUE, 0);
    g_object_unref(child);
    gtk_widget_show(child);
    return NG_SUCCESS;
}
