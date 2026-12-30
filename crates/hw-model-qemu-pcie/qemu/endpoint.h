#ifndef HW_MODEL_QEMU_PCIE_ENDPOINT_H
#define HW_MODEL_QEMU_PCIE_ENDPOINT_H

#include "hw/pci/pci_device.h"
#include "qemu/queue.h"
#include "qemu/event_notifier.h"
#include "system/runstate.h"
#include "pcie-model-session.h"

typedef struct QemuPcieEndpoint QemuPcieEndpoint;

/* One session, notifier and dispatcher per slot. The owner outlives all
 * functions. The controller supplies a distinct PCIDevice per function. */
typedef struct QemuPcieDevice {
    PcieModelSession *session;
    HmpPcieLayout layout;
    QemuPcieEndpoint *functions[HMP_FUNCTIONS];
    Notifier on_exit;
    EventNotifier notifier;
    VMChangeStateEntry *vm_state;
    QEMUBH *bh;
    uint32_t flr_mask;
    uint32_t ready;
    bool kicked;
    bool dispatching;
} QemuPcieDevice;

typedef struct QemuPcieBar {
    MemoryRegion region;
    QemuPcieEndpoint *endpoint;
    uint32_t number;
} QemuPcieBar;

/* Embed in a zero-initialized PCIe function. The BAR regions and their
 * callback contexts live with that QOM instance, not with the DSO session. */
struct QemuPcieEndpoint {
    PCIDevice *pdev;
    PcieModelSession *basic;
    QemuPcieBar bars[QEMU_PCIE_BAR_COUNT];
    QLIST_HEAD(, QemuPcieFeedback) pending;
    int64_t feedback_delay_ms;
    /* The active binding reserves its result slot before taking a command. */
    HmpPcieResources resources;
    HmpPcieMessage feedback;
    QemuPcieDevice *device;
    uint32_t function;
    uint32_t generation;
    bool flr_held;
    bool dispatching;
    bool fatal;
};

/* QEMU owns PCI, timer and lifecycle operations under its BQL. Only the
 * private model worker accesses the DSO session; a failed realize retains
 * neither a thread nor an open session. */
bool qemu_pcie_endpoint_realize(QemuPcieEndpoint *ep, PCIDevice *pdev,
                                const char *library, HmpInput config,
                                int64_t feedback_delay_ms, Error **errp);
bool qemu_pcie_device_open(QemuPcieDevice *dev, const char *library,
                           HmpInput config, Error **errp);
bool qemu_pcie_function_realize(QemuPcieEndpoint *ep, PCIDevice *pdev,
                                QemuPcieDevice *dev, unsigned index, Error **errp);
bool qemu_pcie_requester_start(QemuPcieDevice *dev, Error **errp);
void qemu_pcie_device_close(QemuPcieDevice *dev);
void qemu_pcie_device_stop(QemuPcieDevice *dev, const char *reason);
void qemu_pcie_endpoint_write_config(QemuPcieEndpoint *ep, uint32_t addr,
                                     uint32_t value, int len);
void qemu_pcie_endpoint_reset(QemuPcieEndpoint *ep);
void qemu_pcie_endpoint_exit(QemuPcieEndpoint *ep);

#endif
