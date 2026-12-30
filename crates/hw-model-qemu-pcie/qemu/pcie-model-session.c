/* Thread-affine DSO calls only; no QEMU device, clock, address space or BQL. */
#include <glib.h>
#include <string.h>

#include "hw_model_pipeline_loader.h"
#include "pcie-model-session.h"

typedef enum { OPEN_MODEL, CALL_MODEL, CLOSE_MODEL } RequestKind;

typedef struct {
    RequestKind kind;
    HmpInput input;
    HmpOutput output;
    const char *library;
    char *error;
    size_t error_size;
    uint32_t status;
    gboolean done;
} Request;

struct PcieModelSession {
    const char *binding;
    GThread *thread;
    GMutex lock;
    GCond changed;
    Request *request;
};

static gpointer model_thread(gpointer opaque)
{
    PcieModelSession *s = opaque;
    HmpLoader *model = NULL;

    g_mutex_lock(&s->lock);
    for (;;) {
        while (!s->request) {
            g_cond_wait(&s->changed, &s->lock);
        }
        Request *r = s->request;
        RequestKind kind = r->kind;
        g_mutex_unlock(&s->lock);

        switch (kind) {
        case OPEN_MODEL:
            r->status = hmp_loader_open(&model, r->library, s->binding,
                                        r->input, &r->output, r->error, r->error_size);
            break;
        case CALL_MODEL:
            r->status = hmp_loader_call(model, r->input, &r->output);
            break;
        case CLOSE_MODEL:
            hmp_loader_close(model);
            break;
        }

        g_mutex_lock(&s->lock);
        s->request = NULL;
        r->done = TRUE;
        g_cond_signal(&s->changed);
        if (kind == CLOSE_MODEL) {
            g_mutex_unlock(&s->lock);
            return NULL;
        }
    }
}

/* The slot borrows the caller's stack and buffers until the worker signals
 * completion. A second submission never queues behind a live request. */
static gboolean exchange(PcieModelSession *s, Request *r)
{
    g_mutex_lock(&s->lock);
    if (s->request) {
        g_mutex_unlock(&s->lock);
        return FALSE;
    }
    s->request = r;
    g_cond_signal(&s->changed);
    while (!r->done) {
        g_cond_wait(&s->changed, &s->lock);
    }
    g_mutex_unlock(&s->lock);
    return TRUE;
}

static void free_session(PcieModelSession *s)
{
    g_cond_clear(&s->changed);
    g_mutex_clear(&s->lock);
    g_free(s);
}

static void diagnostic(char *dst, size_t size, const char *message)
{
    if (dst && size) {
        g_strlcpy(dst, message, size);
    }
}

static uint32_t open_session(PcieModelSession **out, const char *library,
                             HmpInput config, const char *binding,
                             void *bytes, size_t length,
                             char *error, size_t error_size)
{
    Request r = {
        .kind = OPEN_MODEL, .library = library, .input = config,
        .output = {bytes, length, 0},
        .error = error, .error_size = error_size,
    };
    GError *thread_error = NULL;
    PcieModelSession *s;

    if (!out || !library || !bytes) {
        diagnostic(error, error_size, "invalid PCIe session arguments");
        return HMP_REJECTED;
    }
    s = g_try_new0(PcieModelSession, 1);
    if (!s) {
        diagnostic(error, error_size, "cannot allocate PCIe model session");
        return HMP_FATAL;
    }
    s->binding = binding;
    g_mutex_init(&s->lock);
    g_cond_init(&s->changed);
    s->thread = g_thread_try_new("pcie-model", model_thread, s, &thread_error);
    if (!s->thread) {
        diagnostic(error, error_size, thread_error->message);
        g_error_free(thread_error);
        free_session(s);
        return HMP_FATAL;
    }
    /* No other caller knows s yet. */
    exchange(s, &r);
    if (r.status == HMP_SUCCESS && r.output.written != length) {
        diagnostic(error, error_size, "invalid PCIe resource record length");
        r.status = HMP_FATAL;
    }
    if (r.status != HMP_SUCCESS) {
        pcie_model_session_close(s);
        return r.status;
    }
    *out = s;
    return HMP_SUCCESS;
}

uint32_t pcie_model_session_open(PcieModelSession **out, const char *library,
                                 HmpInput config, QemuPcieBarSizes *sizes,
                                 char *error, size_t error_size)
{
    return open_session(out, library, config, QEMU_PCIE_BINDING, sizes,
                        sizeof(*sizes), error, error_size);
}

uint32_t pcie_endpoint_open(PcieModelSession **out, const char *library,
                            HmpInput config, HmpPcieLayout *resources,
                            char *error, size_t error_size)
{
    return open_session(out, library, config, HMP_PCIE_ENDPOINT, resources,
                        sizeof(*resources), error, error_size);
}

uint32_t pcie_endpoint_call(PcieModelSession *s,
                            const HmpPcieMessage *input, HmpPcieMessage *output)
{
    if (!s || strcmp(s->binding, HMP_PCIE_ENDPOINT) || !input || !output ||
        input->size > HMP_PCIE_MAX) {
        return HMP_REJECTED;
    }
    size_t len = EP_HEADER;
    if (input->kind == EP_READ_DONE && !input->status) {
        len += input->size;
    }
    Request r = {
        .kind = CALL_MODEL, .input = {(const uint8_t *)input, len},
        .output = {(uint8_t *)output, sizeof(*output), 0},
    };
    if (!exchange(s, &r)) {
        return HMP_REJECTED;
    }
    if (r.status == HMP_SUCCESS) {
        len = EP_HEADER;
        if (r.output.written < len || output->size > HMP_PCIE_MAX ||
            output->bar || output->status || output->function || output->generation) {
            return HMP_FATAL;
        }
        if (output->kind == EP_WRITE) {
            len += output->size;
        }
        if (r.output.written != len) {
            return HMP_FATAL;
        }
    }
    return r.status;
}

uint32_t pcie_model_session_call(PcieModelSession *s, const QemuPcieEvent *event,
                                 QemuPcieReply *reply)
{
    QemuPcieReply value = {0};
    Request r = {
        .kind = CALL_MODEL,
        .input = {(const uint8_t *)event, sizeof(*event)},
        .output = {(uint8_t *)&value, sizeof(value), 0},
    };

    if (!s || strcmp(s->binding, QEMU_PCIE_BINDING) || !event || !reply ||
        !exchange(s, &r)) {
        return HMP_REJECTED;
    }
    if (r.status == HMP_SUCCESS) {
        if (r.output.written != sizeof(value)) {
            return HMP_FATAL;
        }
        *reply = value;
    }
    return r.status;
}

void pcie_model_session_close(PcieModelSession *s)
{
    Request r = {.kind = CLOSE_MODEL};

    if (s) {
        if (!exchange(s, &r)) {
            g_error("PCIe model session close raced an active request");
        }
        g_thread_join(s->thread);
        free_session(s);
    }
}
