/* A plain host. No QEMU headers, BAR layout, PCIe structs or Rust ABI. */
#include "hw_model_pipeline_loader.h"
#include <assert.h>
#include <stdio.h>

int main(int argc, char **argv)
{
    assert(argc == 3);
    uint8_t initial = 250, delta = 1, storage[2] = {0xee, 0xee};
    HmpInput config = {&initial, 1}, event = {&delta, 1};
    HmpOutput output = {storage, sizeof(storage), 91};
    HmpLoader *session = NULL;
    char error[256];
    /* An older DSO used three similarly named functions with incompatible C
     * signatures. Its open must never run, even to inspect a binding ID. */
    assert(hmp_loader_open(&session, argv[2], "accumulator", config, &output,
                          error, sizeof(error)) == HMP_FATAL);
    assert(!session && storage[0] == 0xee && output.written == 91);
    assert(hmp_loader_open(&session, argv[1], "pcie-mmio-dma-read", config, &output,
                          error, sizeof(error)) == HMP_REJECTED);
    assert(!session && storage[0] == 0xee && output.written == 91);
    output.capacity = 0;
    assert(hmp_loader_open(&session, argv[1], "accumulator", config, &output,
                          error, sizeof(error)) == HMP_REJECTED);
    assert(!session && storage[0] == 0xee && output.written == 91);
    output.capacity = sizeof(storage);
    assert(hmp_loader_open(&session, argv[1], "accumulator", config, &output,
                          error, sizeof(error)) == HMP_SUCCESS);
    assert(session && output.written == 1 && storage[0] == 0xa1);

    /* Even though the first *actual* reply fits one byte, the caller has to
     * reserve the binding's maximum. An undersized call must not add 1. */
    output.capacity = 1;
    assert(hmp_loader_call(session, event, &output) == HMP_REJECTED);
    assert(output.written == 1 && storage[0] == 0xa1);
    output.capacity = sizeof(storage);
    assert(hmp_loader_call(session, (HmpInput){NULL, 0}, &output) == HMP_REJECTED);
    assert(hmp_loader_call(session, event, &output) == HMP_SUCCESS);
    assert(output.written == 1 && storage[0] == 251 && storage[1] == 0xee);
    delta = 8;
    assert(hmp_loader_call(session, event, &output) == HMP_SUCCESS);
    assert(output.written == 2 && storage[0] == 3 && storage[1] == 1);
    hmp_loader_close(session);
    puts("PASS: generic loader -> accumulator; mismatch, preflight, 251 -> 259");
    return 0;
}
