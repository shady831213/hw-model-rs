#ifndef HW_MODEL_PIPELINE_H
#define HW_MODEL_PIPELINE_H

#include <stddef.h>
#include <stdint.h>

enum { HMP_SUCCESS = 0, HMP_REJECTED = 1, HMP_FATAL = 2 };

typedef struct {
    const uint8_t *data;
    size_t len;
} HmpInput;

typedef struct {
    uint8_t *data;
    size_t capacity;
    size_t written;
} HmpOutput;

/* Trusted, in-process, native ABI. binding is a NUL-terminated identifier.
 * Reject a mismatch before interpreting config. Each binding defines its own
 * byte encodings and preflights its maximum output size before committing.
 * The caller supplies aligned descriptors and disjoint live buffers; data
 * may be NULL for zero bytes. Buffers are borrowed only for this call.
 * Only success publishes output bytes, written, and (for open) a handle.
 * Rejected is recoverable; after fatal only close is allowed. Handles are
 * thread-affine; do not race call/close, or close from inside a call. A
 * nested call on the same handle must reject without entering the model. */
uint32_t hmp_plugin_open(const char *binding, HmpInput config,
                        HmpOutput *resources, void **handle);
uint32_t hmp_plugin_call(void *handle, HmpInput event, HmpOutput *reply);
void hmp_plugin_close(void *handle);

#endif
