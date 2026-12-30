/* Negative load control for the retired PCIe-only symbols. */
#include <stdint.h>
#include <stdlib.h>
void *qemu_model_open(const char *profile, uint64_t *bytes)
{
    (void)profile;
    (void)bytes;
    abort();
}
void qemu_model_close(void *handle) { (void)handle; abort(); }
uint32_t qemu_model_call(void *handle, const void *event, void *reply)
{
    (void)handle;
    (void)event;
    (void)reply;
    abort();
}
