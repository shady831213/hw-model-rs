#include "hw_model_pipeline_loader.h"

#include <dlfcn.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef uint32_t (*OpenFn)(const char *, HmpInput, HmpOutput *, void **);
typedef uint32_t (*CallFn)(void *, HmpInput, HmpOutput *);
typedef void (*CloseFn)(void *);

struct HmpLoader {
    void *library;
    void *handle;
    CallFn call;
    CloseFn close;
    bool active;
    bool fatal;
};

static void diagnostic(char *message, size_t size, const char *why)
{
    if (message && size) {
        snprintf(message, size, "%s", why);
    }
}

/* POSIX dlsym returns function addresses in a void *. Copy the representation
 * rather than writing through an aliased void ** or using a compiler extension. */
_Static_assert(sizeof(void *) == sizeof(OpenFn) && sizeof(void *) == sizeof(CallFn)
               && sizeof(void *) == sizeof(CloseFn), "unsupported libdl target");
static bool symbol(void *library, const char *name, void *dest, char *error, size_t size)
{
    dlerror();
    void *address = dlsym(library, name);
    const char *why = dlerror();
    if (!address || why) {
        diagnostic(error, size, why ? why : name);
        return false;
    }
    memcpy(dest, &address, sizeof(address));
    return true;
}

/* Keep the host's descriptor separate from plugin metadata. A conforming
 * plugin leaves the borrowed bytes untouched on a non-success return. */
static HmpOutput slot_for(const HmpOutput *output)
{
    return (HmpOutput){output->data, output->capacity, 0};
}

static bool fits(const HmpOutput *slot, const HmpOutput *output)
{
    return slot->data == output->data && slot->capacity == output->capacity
           && slot->written <= output->capacity && (!slot->written || slot->data);
}

uint32_t hmp_loader_open(HmpLoader **out, const char *library, const char *binding,
                        HmpInput config, HmpOutput *resources, char *error, size_t error_size)
{
    OpenFn open_model;
    uint32_t status = HMP_FATAL;
    if (!out || !library || !binding || !resources) {
        diagnostic(error, error_size, "invalid loader arguments");
        return HMP_REJECTED;
    }
    HmpLoader *model = calloc(1, sizeof(*model));
    if (!model) {
        diagnostic(error, error_size, "cannot allocate loader");
        return HMP_FATAL;
    }
    model->library = dlopen(library, RTLD_NOW | RTLD_LOCAL);
    if (!model->library) {
        diagnostic(error, error_size, dlerror());
        goto fail;
    }
    if (!symbol(model->library, "hmp_plugin_open", &open_model, error, error_size)
        || !symbol(model->library, "hmp_plugin_call", &model->call, error, error_size)
        || !symbol(model->library, "hmp_plugin_close", &model->close, error, error_size)) {
        goto fail;
    }
    HmpOutput slot = slot_for(resources);
    status = open_model(binding, config, &slot, &model->handle);
    if (status != HMP_SUCCESS || !model->handle || !fits(&slot, resources)) {
        status = status == HMP_REJECTED ? HMP_REJECTED : HMP_FATAL;
        diagnostic(error, error_size, status == HMP_REJECTED ? "model rejected open" : "model open failed");
        goto fail;
    }
    resources->written = slot.written;
    *out = model;
    return HMP_SUCCESS;
fail:
    hmp_loader_close(model);
    return status;
}

uint32_t hmp_loader_call(HmpLoader *model, HmpInput event, HmpOutput *reply)
{
    if (!model) {
        return HMP_REJECTED;
    }
    if (model->fatal) {
        return HMP_FATAL;
    }
    if (model->active || !reply) {
        return HMP_REJECTED;
    }
    HmpOutput slot = slot_for(reply);
    model->active = true;
    uint32_t status = model->call(model->handle, event, &slot);
    model->active = false;
    if (status == HMP_SUCCESS && fits(&slot, reply)) {
        reply->written = slot.written;
        return HMP_SUCCESS;
    }
    if (status == HMP_REJECTED) {
        return HMP_REJECTED;
    }
    model->fatal = true;
    return HMP_FATAL;
}

void hmp_loader_close(HmpLoader *model)
{
    if (model) {
        if (model->handle) {
            model->close(model->handle);
        }
        if (model->library) {
            dlclose(model->library);
        }
        free(model);
    }
}
