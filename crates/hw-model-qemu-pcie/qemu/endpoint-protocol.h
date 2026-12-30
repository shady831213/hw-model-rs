#ifndef HMP_PCIE_ENDPOINT_PROTOCOL_H
#define HMP_PCIE_ENDPOINT_PROTOCOL_H
#include <stdint.h>
#include <stddef.h>

/* pcie-endpoint-v2. Native headers, no pointers. Only WRITE and successful
 * READ_DONE append size bytes in ascending address order. BAR words use arg.
 * One unacknowledged bus operation per function. */
#define HMP_PCIE_ENDPOINT "pcie-endpoint-v2"
enum { HMP_PCIE_MAX = 4096, HMP_FUNCTIONS = 8, HMP_BAR_64 = 1, HMP_PREFETCH = 2 };
typedef struct {
    uint64_t bytes[6];
    uint32_t flags[6];
    uint32_t msix_bar, vectors, read_max, write_max;
} HmpPcieResources;
/* The model owns a Linux eventfd for the session lifetime. The host must
 * duplicate it before use. Only EP_READY consumes the function-ready mask. */
typedef struct {
    uint32_t count;
    int32_t event_fd;
    HmpPcieResources functions[HMP_FUNCTIONS];
} HmpPcieLayout;
enum {
    EP_BAR_READ = 1, EP_BAR_WRITE, EP_TAKE, EP_READ_DONE, EP_WRITE_DONE, EP_RESET, EP_READY,
    /* Optional v2 extension. Query once before registering capabilities.
     * EP_FLR_BEGIN -> ACK or DRAIN followed by the existing *_DONE -> ACK.
     * Only after controller cleanup: EP_FLR_RELEASE -> ACK, then advance
     * the function generation on both sides. */
    EP_FLR_MASK, EP_FLR_BEGIN, EP_FLR_RELEASE
};
enum {
    EP_ACK, EP_VALUE, EP_EMPTY, EP_READ, EP_WRITE, EP_MSIX, EP_RETRY, EP_MASK, EP_DRAIN
};
typedef struct {
    uint32_t kind, size, bar, status;
    uint64_t address, arg;
    uint32_t function, generation;
    uint8_t data[HMP_PCIE_MAX];
} HmpPcieMessage;
#define EP_HEADER offsetof(HmpPcieMessage, data)
_Static_assert(sizeof(HmpPcieResources) == 88 &&
               offsetof(HmpPcieResources, msix_bar) == 72, "PCIe resources");
_Static_assert(sizeof(HmpPcieLayout) == 712, "PCIe device layout");
_Static_assert(EP_HEADER == 40 && sizeof(HmpPcieMessage) == 40 + HMP_PCIE_MAX,
               "PCIe binding record");
#endif
