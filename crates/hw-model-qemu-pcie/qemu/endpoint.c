/* Shared PCI function lifecycle, BAR dispatch and basic DMA-read host. */
#include "qemu/osdep.h"
#include "qapi/error.h"
#include "qemu/error-report.h"
#include "qemu/bswap.h"
#include "qemu/main-loop.h"
#include "qemu/timer.h"
#include "system/system.h"
#include "hw/pci/msix.h"
#include "endpoint.h"
#include "trace.h"

typedef struct QemuPcieFeedback {
    QemuPcieEndpoint *endpoint;
    QEMUTimer *timer;
    QemuPcieEvent event;
    QLIST_ENTRY(QemuPcieFeedback) node;
} QemuPcieFeedback;

static MemTxResult deliver_basic(QemuPcieEndpoint *ep, const QemuPcieEvent *in,
                                 uint64_t *value);

/* Neither timer callbacks nor PCI exit have an error return. */
static void require_bql(const char *operation)
{
    if (!bql_locked()) {
        error_report("PCIe endpoint: %s without the BQL", operation);
        abort();
    }
}

static void feedback_due(void *opaque)
{
    QemuPcieFeedback *f = opaque;

    require_bql("timer delivery");
    QLIST_REMOVE(f, node);
    deliver_basic(f->endpoint, &f->event, NULL);
    timer_free(f->timer);
    g_free(f);
}

static void issue_dma_read(QemuPcieEndpoint *ep, const QemuPcieReply *out)
{
    uint8_t bytes[sizeof(uint64_t)] = {};
    MemTxResult tx;
    QemuPcieFeedback *f;
    uint64_t value;
    int64_t now;

    tx = pci_dma_read(ep->pdev, out->dma_address, bytes, out->dma_size);
    value = tx == MEMTX_OK ? ldq_le_p(bytes) : 0;
    trace_qemu_pcie_model_dma(out->dma_address, out->dma_size, out->dma_token,
                              value, tx);
    if (!ep->basic) {
        return;
    }
    f = g_new0(QemuPcieFeedback, 1);
    f->endpoint = ep;
    f->event = (QemuPcieEvent) {
        .kind = QEMU_PCIE_DMA_DONE,
        .size = out->dma_size,
        .value = value,
        .token = out->dma_token,
        .dma_failed = tx != MEMTX_OK,
    };
    f->timer = timer_new_ms(QEMU_CLOCK_VIRTUAL, feedback_due, f);
    QLIST_INSERT_HEAD(&ep->pending, f, node);
    now = qemu_clock_get_ms(QEMU_CLOCK_VIRTUAL);
    /* Queue even a zero delay. timer_mod scales the absolute deadline to ns. */
    timer_mod(f->timer,
              now + MIN(ep->feedback_delay_ms, INT64_MAX / SCALE_MS - now));
}

/* Enter only under the BQL. A DMA can route back to the same function's
 * BAR even outside QEMU's device MMIO reentrancy guard. */
static bool can_dispatch(QemuPcieEndpoint *ep)
{
    return bql_locked() && !ep->dispatching && !ep->fatal && !ep->flr_held &&
           (ep->device ? ep->device->session : ep->basic);
}

static MemTxResult deliver_basic(QemuPcieEndpoint *ep, const QemuPcieEvent *in,
                                 uint64_t *value)
{
    QemuPcieReply out = {};
    g_autoptr(Object) dma_owner = NULL;
    uint32_t status;

    if (!can_dispatch(ep)) {
        return MEMTX_ERROR;
    }
    ep->dispatching = true;
    status = pcie_model_session_call(ep->basic, in, &out);
    trace_qemu_pcie_model_call(in->kind, in->size, in->offset, in->value,
                               in->token, in->dma_failed, status,
                               status == HMP_SUCCESS ? out.value : 0, in->bar);
    if (status == HMP_SUCCESS && out.dma_size > sizeof(uint64_t)) {
        status = HMP_FATAL;
    }
    if (status == HMP_SUCCESS) {
        if (out.dma_size) {
            /* DMA can reach another device's MMIO. Keep our callback storage
             * alive until this frame returns, without pinning it across timers. */
            dma_owner = object_ref(ep->pdev);
            issue_dma_read(ep, &out);
        }
        if (value) {
            *value = out.value;
        }
    } else if (status != HMP_REJECTED) {
        ep->fatal = true;
    }
    ep->dispatching = false;
    return status == HMP_SUCCESS && ep->basic ? MEMTX_OK : MEMTX_ERROR;
}

static MemTxResult access_bar(QemuPcieBar *bar, hwaddr addr, uint64_t *value,
                              unsigned size, bool write)
{
    QemuPcieEndpoint *ep = bar->endpoint;

    if (!ep->device) {
        QemuPcieEvent event = {
            .kind = write ? QEMU_PCIE_WRITE : QEMU_PCIE_READ,
            .size = size, .offset = addr, .value = *value, .bar = bar->number,
        };
        return deliver_basic(ep, &event, write ? NULL : value);
    }

    HmpPcieMessage request = {
        .kind = write ? EP_BAR_WRITE : EP_BAR_READ,
        .function = ep->function, .generation = ep->generation,
        .bar = bar->number, .size = size, .address = addr, .arg = *value,
    }, response;
    uint32_t status;

    if (!can_dispatch(ep)) {
        return MEMTX_ERROR;
    }
    ep->dispatching = true;
    status = pcie_endpoint_call(ep->device->session, &request, &response);
    if (status == HMP_SUCCESS) {
        if (response.kind != (write ? EP_ACK : EP_VALUE)) {
            status = HMP_FATAL;
        } else if (!write) {
            *value = response.arg;
        }
    }
    trace_qemu_pcie_model_access(ep->function, ep->generation, bar->number,
                                 addr, size, write, status);
    if (status != HMP_SUCCESS && status != HMP_REJECTED) {
        qemu_pcie_device_stop(ep->device, "invalid BAR response");
    }
    ep->dispatching = false;
    return status == HMP_SUCCESS ? MEMTX_OK : MEMTX_ERROR;
}

static MemTxResult read_bar(void *opaque, hwaddr addr, uint64_t *value,
                            unsigned size, MemTxAttrs attrs)
{
    *value = 0;
    return access_bar(opaque, addr, value, size, false);
}

static MemTxResult write_bar(void *opaque, hwaddr addr, uint64_t value,
                             unsigned size, MemTxAttrs attrs)
{
    return access_bar(opaque, addr, &value, size, true);
}

static const MemoryRegionOps bar_ops = {
    .read_with_attrs = read_bar,
    .write_with_attrs = write_bar,
    .endianness = DEVICE_LITTLE_ENDIAN,
    .valid = { .min_access_size = 1, .max_access_size = 8, .unaligned = true },
    .impl = { .min_access_size = 1, .max_access_size = 8, .unaligned = true },
};

static bool valid_resources(PCIDevice *pdev, HmpPcieResources *r, Error **errp)
{
    bool occupied[QEMU_PCIE_BAR_COUNT] = {};

    if (r->read_max > HMP_PCIE_MAX || r->write_max > HMP_PCIE_MAX ||
        r->vectors > PCI_MSIX_FLAGS_QSIZE + 1 || r->msix_bar >= ARRAY_SIZE(occupied) ||
        (!r->vectors && r->msix_bar)) {
        error_setg(errp, "invalid PCIe DMA limits or MSI-X layout");
        return false;
    }
    if (r->vectors) {
        occupied[r->msix_bar] = true;
    }
    for (unsigned i = 0; i < ARRAY_SIZE(occupied); i++) {
        uint64_t size = r->bytes[i];
        bool wide = r->flags[i] & HMP_BAR_64;

        if (pdev->io_regions[i].size ||
            (!size && r->flags[i]) ||
            (r->flags[i] & ~(HMP_BAR_64 | HMP_PREFETCH)) ||
            (size && (occupied[i] || size < 16 || (size & (size - 1)) ||
                      (!wide && size > UINT32_MAX))) ||
            (wide && (i == 5 || occupied[i + 1]))) {
            error_setg(errp, "invalid or overlapping PCIe BAR%u", i);
            return false;
        }
        if (wide) {
            occupied[i + 1] = true;
        }
    }
    return true;
}

static bool realize(QemuPcieEndpoint *ep, PCIDevice *pdev, Error **errp)
{
    HmpPcieResources *r = &ep->resources;

    if (!bql_locked() || ep->pdev) {
        error_setg(errp, "invalid PCIe function initialization");
        return false;
    }
    if (!valid_resources(pdev, r, errp)) {
        return false;
    }
    if (pcie_endpoint_cap_init(pdev, 0) < 0) {
        error_setg(errp, "cannot create PCIe endpoint capability");
        return false;
    }
    if (r->vectors) {
        if (msix_init_exclusive_bar(pdev, r->vectors, r->msix_bar, errp) < 0) {
            object_unparent(OBJECT(&pdev->msix_exclusive_bar));
            pcie_cap_exit(pdev);
            return false;
        }
        for (unsigned i = 0; i < r->vectors; i++) {
            msix_vector_use(pdev, i);
        }
    }
    ep->pdev = pdev;
    QLIST_INIT(&ep->pending);
    for (unsigned i = 0; i < ARRAY_SIZE(r->bytes); i++) {
        QemuPcieBar *bar = &ep->bars[i];
        uint8_t type = PCI_BASE_ADDRESS_SPACE_MEMORY;

        if (!r->bytes[i]) {
            continue;
        }
        if (r->flags[i] & HMP_BAR_64) {
            type |= PCI_BASE_ADDRESS_MEM_TYPE_64;
        }
        if (r->flags[i] & HMP_PREFETCH) {
            type |= PCI_BASE_ADDRESS_MEM_PREFETCH;
        }
        g_autofree char *name =
            g_strdup_printf("%s-bar%u", object_get_typename(OBJECT(pdev)), i);
        bar->endpoint = ep;
        bar->number = i;
        memory_region_init_io(&bar->region, OBJECT(pdev), &bar_ops,
                              bar, name, r->bytes[i]);
        pci_register_bar(pdev, i, type, &bar->region);
    }
    return true;
}

bool qemu_pcie_endpoint_realize(QemuPcieEndpoint *ep, PCIDevice *pdev,
                                const char *library, HmpInput config,
                                int64_t feedback_delay_ms, Error **errp)
{
    char error[256];

    if (!bql_locked() || ep->pdev || feedback_delay_ms < 0) {
        error_setg(errp, "invalid PCIe endpoint initialization");
        return false;
    }
    ep->feedback_delay_ms = feedback_delay_ms;
    if (pcie_model_session_open(&ep->basic, library, config, &ep->resources.bytes,
                                error, sizeof(error)) != HMP_SUCCESS) {
        error_setg(errp, "cannot open PCIe model: %s", error);
        return false;
    }
    if (!memcmp(ep->resources.bytes, (QemuPcieBarSizes){0}, sizeof(QemuPcieBarSizes))) {
        error_setg(errp, "PCIe model declares no memory BARs");
    } else if (realize(ep, pdev, errp)) {
        return true;
    }
    pcie_model_session_close(g_steal_pointer(&ep->basic));
    return false;
}

/* QEMU shutdown does not unrealize every QOM device. Release the plugin
 * and its external workers on normal process exit as well as unplug. */
static void device_exiting(Notifier *n, void *opaque)
{
    qemu_pcie_device_close(container_of(n, QemuPcieDevice, on_exit));
}

void qemu_pcie_device_close(QemuPcieDevice *dev)
{
    require_bql("device close");
    if (!dev->session) {
        return;
    }
    qemu_remove_exit_notifier(&dev->on_exit);
    if (dev->bh) {
        event_notifier_set_handler(&dev->notifier, NULL);
        qemu_del_vm_change_state_handler(dev->vm_state);
        qemu_bh_delete(dev->bh);
        dev->bh = NULL;
        event_notifier_cleanup(&dev->notifier);
    }
    pcie_model_session_close(g_steal_pointer(&dev->session));
    trace_qemu_pcie_model_close(dev->layout.count);
}

bool qemu_pcie_device_open(QemuPcieDevice *dev, const char *library,
                           HmpInput config, Error **errp)
{
    HmpPcieMessage query = { .kind = EP_FLR_MASK }, reply;
    uint32_t status;
    char error[256];

    require_bql("device open");
    if (dev->session) {
        error_setg(errp, "PCIe device already open");
        return false;
    }
    if (pcie_endpoint_open(&dev->session, library, config, &dev->layout,
                           error, sizeof(error)) != HMP_SUCCESS) {
        error_setg(errp, "cannot open PCIe model: %s", error);
        return false;
    }
    dev->on_exit.notify = device_exiting;
    qemu_add_exit_notifier(&dev->on_exit);
    if (!dev->layout.count || dev->layout.count > HMP_FUNCTIONS) {
        error_setg(errp, "invalid PCIe function count");
        qemu_pcie_device_close(dev);
        return false;
    }
    /* A v2 plugin predating the optional query rejects it without commit. */
    status = pcie_endpoint_call(dev->session, &query, &reply);
    if (status == HMP_REJECTED) {
        dev->flr_mask = 0;
    } else if (status == HMP_SUCCESS && reply.kind == EP_MASK &&
               reply.arg < (1u << dev->layout.count)) {
        dev->flr_mask = reply.arg;
    } else {
        error_setg(errp, "invalid PCIe FLR capability mask");
        qemu_pcie_device_close(dev);
        return false;
    }
    return true;
}

bool qemu_pcie_function_realize(QemuPcieEndpoint *ep, PCIDevice *pdev,
                                QemuPcieDevice *dev, unsigned index, Error **errp)
{
    if (!dev->session || index >= dev->layout.count || dev->functions[index]) {
        error_setg(errp, "invalid PCIe function binding");
        return false;
    }
    ep->resources = dev->layout.functions[index];
    if (!realize(ep, pdev, errp)) {
        return false;
    }
    if (dev->flr_mask & (1u << index)) {
        pcie_cap_flr_init(pdev);
    }
    ep->function = index;
    ep->device = dev;
    dev->functions[index] = ep;
    return true;
}

void qemu_pcie_endpoint_exit(QemuPcieEndpoint *ep)
{
    QemuPcieFeedback *f;

    require_bql("PCI exit");
    if (!ep->pdev) {
        return;
    }
    if (ep->device) {
        ep->device->functions[ep->function] = NULL;
        ep->device = NULL;
        if (ep->feedback.kind) {
            warn_report("PCIe endpoint closed with unacknowledged memory result");
        }
    }
    if (ep->resources.vectors) {
        for (unsigned i = 0; i < ep->resources.vectors; i++) {
            msix_vector_unuse(ep->pdev, i);
        }
        msix_uninit_exclusive_bar(ep->pdev);
    }
    while ((f = QLIST_FIRST(&ep->pending))) {
        QLIST_REMOVE(f, node);
        timer_free(f->timer);
        g_free(f);
    }
    pcie_model_session_close(g_steal_pointer(&ep->basic));
    pcie_cap_exit(ep->pdev);
    ep->pdev = NULL;
    /* PCI has unmapped the BARs; their QOM owner retains their storage. */
}
