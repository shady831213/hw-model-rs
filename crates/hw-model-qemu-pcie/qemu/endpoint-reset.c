/* A PCIe FLR in this QEMU revision is synchronous. The device callback
 * precedes generic PCI cleanup. Only the configuration writer sees its end. */
#include "qemu/osdep.h"
#include "qemu/error-report.h"
#include "hw/pci/pcie.h"
#include "endpoint.h"
#include "trace.h"

static bool flr_requested(PCIDevice *pdev)
{
    return pci_get_word(pdev->config + pdev->exp.exp_cap + PCI_EXP_DEVCTL) &
           PCI_EXP_DEVCTL_BCR_FLR;
}

/* A rejected reset cannot be retried inside QEMU's void reset callback.
 * Quarantine this function. A fatal DSO error poisons the shared session. */
static bool flr_call(QemuPcieEndpoint *ep, const HmpPcieMessage *in,
                     uint32_t expected)
{
    HmpPcieMessage out;
    uint32_t status = pcie_endpoint_call(ep->device->session, in, &out);

    if (status == HMP_SUCCESS && out.kind == expected) {
        return true;
    }
    ep->fatal = true;
    if (status == HMP_REJECTED) {
        error_report("PCIe function %u stopped: FLR rejected", ep->function);
    } else {
        qemu_pcie_device_stop(ep->device, "invalid FLR handshake");
    }
    return false;
}

static void begin_flr(QemuPcieEndpoint *ep)
{
    HmpPcieMessage begin = {
        .kind = EP_FLR_BEGIN, .function = ep->function, .generation = ep->generation,
    };
    HmpPcieMessage *saved = &ep->feedback;

    if (ep->dispatching || ep->flr_held) {
        /* A reset re-entering the same bus access has no result to drain. */
        ep->fatal = true;
        error_report("PCIe function %u stopped: reentrant FLR", ep->function);
        return;
    }
    ep->flr_held = true;
    ep->device->ready &= ~(1u << ep->function);
    trace_qemu_pcie_model_flr(ep->function, ep->generation, "begin", saved->kind);
    if (!flr_call(ep, &begin, saved->kind ? EP_DRAIN : EP_ACK)) {
        return;
    }
    if (saved->kind) {
        /* The synchronous DMA already ran. Deliver the original payload
         * and status to reset cleanup, even after an earlier EP_RETRY. */
        if (!flr_call(ep, saved, EP_ACK)) {
            return;
        }
        saved->kind = 0;
    }
    trace_qemu_pcie_model_flr(ep->function, ep->generation, "done", 0);
}

void qemu_pcie_endpoint_reset(QemuPcieEndpoint *ep)
{
    QemuPcieDevice *dev = ep->device;
    HmpPcieMessage in = {
        .kind = EP_RESET, .function = ep->function, .generation = ep->generation,
    }, out;

    if (!dev || !dev->session) {
        return;
    }
    if (flr_requested(ep->pdev)) {
        if (!ep->fatal) {
            begin_flr(ep);
        }
        return;
    }
    /* System reset requires every function to be idle. A previous FLR
     * failure left this function quarantined with unknown model state. */
    if (ep->fatal || ep->dispatching || ep->flr_held || ep->feedback.kind ||
        pcie_endpoint_call(dev->session, &in, &out) != HMP_SUCCESS ||
        out.kind != EP_ACK) {
        qemu_pcie_device_stop(dev, "reset rejected or transaction still in flight");
        return;
    }
    ep->generation++;
}

void qemu_pcie_endpoint_write_config(QemuPcieEndpoint *ep, uint32_t addr,
                                     uint32_t value, int len)
{
    PCIDevice *pdev = ep->pdev;

    pci_default_write_config(pdev, addr, value, len);
    if (!ep->device || !flr_requested(pdev)) {
        return;
    }
    /* Calls the device reset above, resets PCI and MSI-X, then clears FLR. */
    pcie_cap_flr_write_config(pdev, addr, value, len);
    if (ep->device && ep->device->session && ep->flr_held && !ep->fatal) {
        HmpPcieMessage release = {
            .kind = EP_FLR_RELEASE, .function = ep->function,
            .generation = ep->generation,
        };
        if (flr_call(ep, &release, EP_ACK)) {
            trace_qemu_pcie_model_flr(ep->function, ep->generation, "release", 0);
            ep->generation++;
            ep->flr_held = false;
        }
    }
}
