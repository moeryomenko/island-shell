/* Test client for the virtual input protocols in a private headless compositor. */
#define _GNU_SOURCE
#include <assert.h>
#include <linux/input-event-codes.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include <wayland-client.h>
#include <xkbcommon/xkbcommon.h>

static const struct wl_message keyboard_requests[] = {
    {"keymap", "uhu", NULL}, {"key", "uuu", NULL},
    {"modifiers", "uuuu", NULL}, {"destroy", "", NULL},
};
static const struct wl_interface keyboard_interface = {
    "zwp_virtual_keyboard_v1", 1, 4, keyboard_requests, 0, NULL,
};
static const struct wl_interface *keyboard_factory_types[] = {
    &wl_seat_interface, &keyboard_interface,
};
static const struct wl_message keyboard_factory_request[] = {
    {"create_virtual_keyboard", "on", keyboard_factory_types},
};
static const struct wl_interface keyboard_factory_interface = {
    "zwp_virtual_keyboard_manager_v1", 1, 1, keyboard_factory_request, 0, NULL,
};
static const struct wl_message pointer_requests[] = {
    {"motion", "uff", NULL}, {"motion_absolute", "uuuuu", NULL},
    {"button", "uuu", NULL}, {"axis", "uuf", NULL}, {"frame", "", NULL},
    {"axis_source", "u", NULL}, {"axis_stop", "uu", NULL},
    {"axis_discrete", "uufi", NULL}, {"destroy", "", NULL},
};
static const struct wl_interface pointer_interface = {
    "zwlr_virtual_pointer_v1", 1, 9, pointer_requests, 0, NULL,
};
static const struct wl_interface *pointer_factory_types[] = {
    &wl_seat_interface, &pointer_interface,
};
static const struct wl_message pointer_factory_request[] = {
    {"create_virtual_pointer", "?on", pointer_factory_types}, {"destroy", "", NULL},
};
static const struct wl_interface pointer_factory_interface = {
    "zwlr_virtual_pointer_manager_v1", 1, 2, pointer_factory_request, 0, NULL,
};

struct Devices {
    struct wl_proxy *seat;
    struct wl_proxy *keyboard_factory;
    struct wl_proxy *pointer_factory;
};

static void global(void *data, struct wl_registry *registry, uint32_t id,
                   const char *name, uint32_t version) {
    (void)version;
    struct Devices *devices = data;
    if (strcmp(name, wl_seat_interface.name) == 0) {
        devices->seat = wl_registry_bind(registry, id, &wl_seat_interface, 1);
    } else if (strcmp(name, keyboard_factory_interface.name) == 0) {
        devices->keyboard_factory = wl_registry_bind(registry, id, &keyboard_factory_interface, 1);
    } else if (strcmp(name, pointer_factory_interface.name) == 0) {
        devices->pointer_factory = wl_registry_bind(registry, id, &pointer_factory_interface, 1);
    }
}

static void removed(void *data, struct wl_registry *registry, uint32_t id) {
    (void)data;
    (void)registry;
    (void)id;
}

static void send_keys(struct wl_display *display, struct Devices *devices,
                      int count, char **keys) {
    assert(devices->keyboard_factory);
    struct wl_proxy *keyboard = wl_proxy_marshal_flags(
        devices->keyboard_factory, 0, &keyboard_interface, 1, 0, devices->seat, NULL);
    struct xkb_context *context = xkb_context_new(XKB_CONTEXT_NO_FLAGS);
    const struct xkb_rule_names rules = {.layout = "us"};
    struct xkb_keymap *keymap = xkb_keymap_new_from_names(context, &rules, 0);
    char *description = xkb_keymap_get_as_string(keymap, XKB_KEYMAP_FORMAT_TEXT_V1);
    uint32_t size = strlen(description) + 1;
    int fd = memfd_create("launcher fixture keymap", MFD_CLOEXEC);
    assert(fd >= 0 && write(fd, description, size) == size);
    wl_proxy_marshal_flags(keyboard, 0, NULL, 1, 0, 1u, fd, size);
    close(fd);
    assert(wl_display_roundtrip(display) >= 0);
    usleep(100000);
    for (int i = 0; i < count; ++i) {
        uint32_t key = strtoul(keys[i], NULL, 10);
        wl_proxy_marshal_flags(keyboard, 1, NULL, 1, 0, (uint32_t)(2 * i), key, 1u);
        wl_proxy_marshal_flags(keyboard, 1, NULL, 1, 0, (uint32_t)(2 * i + 1), key, 0u);
        assert(wl_display_roundtrip(display) >= 0);
        usleep(45000);
    }
    wl_proxy_marshal_flags(keyboard, 3, NULL, 1, WL_MARSHAL_FLAG_DESTROY);
    free(description);
    xkb_keymap_unref(keymap);
    xkb_context_unref(context);
}

static void click(struct wl_display *display, struct Devices *devices, char **args) {
    assert(devices->pointer_factory);
    struct wl_proxy *pointer = wl_proxy_marshal_flags(
        devices->pointer_factory, 0, &pointer_interface, 1, 0, devices->seat, NULL);
    uint32_t x = strtoul(args[0], NULL, 10), y = strtoul(args[1], NULL, 10);
    uint32_t width = strtoul(args[2], NULL, 10), height = strtoul(args[3], NULL, 10);
    wl_proxy_marshal_flags(pointer, 1, NULL, 1, 0, 0u, x, y, width, height);
    wl_proxy_marshal_flags(pointer, 4, NULL, 1, 0);
    assert(wl_display_roundtrip(display) >= 0);
    usleep(100000);
    wl_proxy_marshal_flags(pointer, 2, NULL, 1, 0, 1u, (uint32_t)BTN_LEFT, 1u);
    wl_proxy_marshal_flags(pointer, 4, NULL, 1, 0);
    wl_proxy_marshal_flags(pointer, 2, NULL, 1, 0, 2u, (uint32_t)BTN_LEFT, 0u);
    wl_proxy_marshal_flags(pointer, 4, NULL, 1, 0);
    assert(wl_display_roundtrip(display) >= 0);
    wl_proxy_marshal_flags(pointer, 8, NULL, 1, WL_MARSHAL_FLAG_DESTROY);
}

int main(int argc, char **argv) {
    assert(argc >= 3);
    struct wl_display *display = wl_display_connect(NULL);
    assert(display);
    struct wl_registry *registry = wl_display_get_registry(display);
    struct wl_registry_listener listener = {.global = global, .global_remove = removed};
    struct Devices devices = {0};
    wl_registry_add_listener(registry, &listener, &devices);
    assert(wl_display_roundtrip(display) >= 0 && devices.seat);
    if (strcmp(argv[1], "key") == 0) {
        send_keys(display, &devices, argc - 2, argv + 2);
    } else {
        assert(strcmp(argv[1], "click") == 0 && argc == 6);
        click(display, &devices, argv + 2);
    }
    wl_display_roundtrip(display);
    wl_display_disconnect(display);
    return 0;
}
