#ifndef QEMU_PCIE_MODEL_H
#define QEMU_PCIE_MODEL_H
#include <stddef.h>
#include <stdint.h>

/* Config is model-defined (the example passes UTF-8 without a terminator).
 * Resources are native byte sizes indexed by PCI BAR number; zero is absent.
 * Each declared slot is a 32-bit memory BAR. Event and reply are native-endian.
 * Guest BAR and DMA words are little-endian, independently of this ABI. */
#define QEMU_PCIE_BINDING "pcie-mmio-dma-read"
enum { QEMU_PCIE_BAR_COUNT = 6 };
typedef uint64_t QemuPcieBarSizes[QEMU_PCIE_BAR_COUNT];
_Static_assert(sizeof(QemuPcieBarSizes) == 48, "PCI BAR resource layout");

enum { QEMU_PCIE_READ = 1, QEMU_PCIE_WRITE, QEMU_PCIE_DMA_DONE, QEMU_PCIE_IDLE_RESET };
typedef struct {
    uint32_t kind, size;
    uint64_t offset, value, token;
    uint32_t dma_failed, bar;       /* 0..5 for MMIO, zero for other events */
} QemuPcieEvent;
typedef struct {
    uint64_t value;                 /* synchronous MMIO read result */
    uint64_t dma_address, dma_token;
    uint32_t dma_size, reserved;    /* zero: no effect; else 1..8 bytes */
} QemuPcieReply;

_Static_assert(sizeof(QemuPcieEvent) == 40 && offsetof(QemuPcieEvent, kind) == 0
               && offsetof(QemuPcieEvent, size) == 4 && offsetof(QemuPcieEvent, offset) == 8
               && offsetof(QemuPcieEvent, value) == 16 && offsetof(QemuPcieEvent, token) == 24
               && offsetof(QemuPcieEvent, dma_failed) == 32 && offsetof(QemuPcieEvent, bar) == 36,
               "PCIe event layout");
_Static_assert(sizeof(QemuPcieReply) == 32 && offsetof(QemuPcieReply, value) == 0
               && offsetof(QemuPcieReply, dma_address) == 8 && offsetof(QemuPcieReply, dma_token) == 16
               && offsetof(QemuPcieReply, dma_size) == 24 && offsetof(QemuPcieReply, reserved) == 28,
               "PCIe reply layout");
#endif
