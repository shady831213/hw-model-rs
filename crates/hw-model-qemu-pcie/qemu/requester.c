/* Main-loop requester. One notification source per device, one retained
 * terminal per function. All QEMU objects are accessed under the BQL. */
#include "qemu/osdep.h"
#include "qapi/error.h"
#include "qemu/error-report.h"
#include "qemu/main-loop.h"
#include "hw/pci/msix.h"
#include "endpoint.h"
#include "trace.h"

void qemu_pcie_device_stop(QemuPcieDevice *dev, const char *reason)
{
    if (dev->session) {
        error_report("PCIe endpoint stopped: %s", reason);
        qemu_pcie_device_close(dev);
    }
}

static void memory(QemuPcieEndpoint *ep, const HmpPcieMessage *cmd)
{
    HmpPcieMessage *f = &ep->feedback;
    bool write = cmd->kind == EP_WRITE;
    uint32_t max = write ? ep->resources.write_max : ep->resources.read_max;

    if (!cmd->size || cmd->size > max ||
        cmd->address > UINT64_MAX - (cmd->size - 1)) {
        qemu_pcie_device_stop(ep->device, "invalid memory command");
        return;
    }
    f->kind = write ? EP_WRITE_DONE : EP_READ_DONE;
    f->function = ep->function;
    f->generation = ep->generation;
    f->size = cmd->size;
    f->arg = cmd->arg;
    /* System reset can clear PCI_COMMAND without refreshing is_master. */
    if (!ep->pdev->is_master ||
        !(pci_get_word(ep->pdev->config + PCI_COMMAND) & PCI_COMMAND_MASTER)) {
        f->status = MEMTX_ERROR;
    } else if (write) {
        f->status = pci_dma_write(ep->pdev, cmd->address, cmd->data, cmd->size);
    } else {
        f->status = pci_dma_read(ep->pdev, cmd->address, f->data, cmd->size);
    }
    trace_qemu_pcie_model_memory(ep->function, ep->generation, write, cmd->address,
                                 cmd->size, cmd->arg, f->status);
}

static void interrupt(QemuPcieEndpoint *ep, uint64_t vector)
{
    if (vector >= ep->resources.vectors) {
        qemu_pcie_device_stop(ep->device, "invalid MSI-X vector");
        return;
    }
    if (!msix_enabled(ep->pdev)) {
        /* QEMU e545d8bb resets the table and control bits but may
         * retain the old function mask. Re-evaluate the current
         * control word before leaving a pending bit for re-enable.
         * This hook reads config; it does not write guest bits. */
        unsigned flags = ep->pdev->msix_cap + PCI_MSIX_FLAGS;
        msix_write_config(ep->pdev, flags,
                          pci_get_word(ep->pdev->config + flags), 2);
    }
    trace_qemu_pcie_model_msix(ep->function, ep->generation, vector,
                               msix_enabled(ep->pdev), msix_is_masked(ep->pdev, vector));
    if (msix_enabled(ep->pdev)) {
        msix_notify(ep->pdev, vector);
    } else {
        /* Retain one pending reason per vector while MSI-X is
         * disabled. QEMU delivers on enable and unmask. */
        msix_set_pending(ep->pdev, vector);
    }
}

/* True asks for one more visit in a later BH. Empty and Retry both park
 * this function until the producer explicitly indicates readiness again. */
static bool service_function(QemuPcieEndpoint *ep)
{
    QemuPcieDevice *dev = ep->device;
    HmpPcieMessage *f = &ep->feedback;
    HmpPcieMessage take = {
        .kind = EP_TAKE, .function = ep->function, .generation = ep->generation,
    }, out;

    if (f->kind) {
        if (pcie_endpoint_call(dev->session, f, &out) != HMP_SUCCESS ||
            (out.kind != EP_ACK && out.kind != EP_RETRY)) {
            qemu_pcie_device_stop(dev, "invalid memory terminal response");
            return false;
        }
        trace_qemu_pcie_model_terminal(ep->function, ep->generation, f->arg,
                                       out.kind == EP_RETRY);
        if (out.kind == EP_RETRY) {
            return false;
        }
        f->kind = 0;
        return true;
    }
    if (pcie_endpoint_call(dev->session, &take, &out) != HMP_SUCCESS) {
        qemu_pcie_device_stop(dev, "cannot collect command");
        return false;
    }
    switch (out.kind) {
    case EP_EMPTY:
        return false;
    case EP_READ:
    case EP_WRITE:
        memory(ep, &out);
        return true;
    case EP_MSIX:
        interrupt(ep, out.arg);
        return true;
    default:
        qemu_pcie_device_stop(dev, "invalid command");
        return false;
    }
}

static void dispatch(void *opaque)
{
    QemuPcieDevice *dev = opaque;
    g_autoptr(Object) owner = NULL;
    uint32_t round;

    assert(bql_locked());
    if (!dev->session || dev->dispatching || !runstate_is_running()) {
        return;
    }
    /* DMA can re-enter the bus or even remove the device. Pin both storage
     * owners and recheck the session before touching another function. */
    owner = object_ref(dev->functions[0]->pdev);
    dev->dispatching = true;
    if (dev->kicked) {
        HmpPcieMessage in = { .kind = EP_READY }, out;

        dev->kicked = false;
        if (pcie_endpoint_call(dev->session, &in, &out) != HMP_SUCCESS ||
            out.kind != EP_MASK || out.arg >= (1u << dev->layout.count)) {
            qemu_pcie_device_stop(dev, "invalid requester notification");
            dev->dispatching = false;
            return;
        }
        dev->ready |= out.arg;
    }
    round = dev->ready;
    dev->ready = 0;
    for (unsigned i = 0; dev->session && i < dev->layout.count; i++) {
        QemuPcieEndpoint *ep = dev->functions[i];
        g_autoptr(Object) function = NULL;

        if (!(round & (1u << i)) || !ep || ep->fatal || ep->flr_held) {
            continue;
        }
        function = object_ref(ep->pdev);
        ep->dispatching = true;
        if (service_function(ep)) {
            dev->ready |= 1u << i;
        }
        ep->dispatching = false;
    }
    dev->dispatching = false;
    if (dev->bh && (dev->ready || dev->kicked)) {
        qemu_bh_schedule(dev->bh);
    }
}

static void notified(EventNotifier *n)
{
    QemuPcieDevice *dev = container_of(n, QemuPcieDevice, notifier);

    if (event_notifier_test_and_clear(n)) {
        trace_qemu_pcie_model_notify(runstate_is_running());
        dev->kicked = true;
        qemu_bh_schedule(dev->bh);
    }
}

static void vm_changed(void *opaque, bool running, RunState state)
{
    QemuPcieDevice *dev = opaque;

    if (running && (dev->ready || dev->kicked)) {
        qemu_bh_schedule(dev->bh);
    }
}

bool qemu_pcie_requester_start(QemuPcieDevice *dev, Error **errp)
{
    for (unsigned i = 0; i < dev->layout.count; i++) {
        HmpPcieResources *r = &dev->layout.functions[i];

        if (!dev->functions[i]) {
            error_setg(errp, "missing PCIe function %u", i);
            return false;
        }
        if (r->read_max || r->write_max || r->vectors) {
            dev->ready |= 1u << i;
        }
    }
    if (!dev->ready) {
        return true;
    }
#ifdef CONFIG_EVENTFD
    int fd = fcntl(dev->layout.event_fd, F_DUPFD_CLOEXEC, 0);
    if (fd < 0) {
        error_setg_errno(errp, errno, "cannot duplicate PCIe notification fd");
        return false;
    }
    event_notifier_init_fd(&dev->notifier, fd);
    dev->bh = qemu_bh_new(dispatch, dev);
    dev->vm_state = qemu_add_vm_change_state_handler(vm_changed, dev);
    event_notifier_set_handler(&dev->notifier, notified);
    qemu_bh_schedule(dev->bh);
    return true;
#else
    error_setg(errp, "PCIe requester requires eventfd");
    return false;
#endif
}
