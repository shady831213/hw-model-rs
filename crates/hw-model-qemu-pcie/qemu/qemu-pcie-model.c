/* Example QOM declaration for a profile-configured PCIe model DSO. */
#include "qemu/osdep.h"
#include "qapi/error.h"
#include "hw/core/qdev-properties.h"
#include "migration/vmstate.h"
#include "qemu/module.h"
#include "endpoint.h"

#define TYPE_QEMU_PCIE_MODEL "qemu-pcie-model"
OBJECT_DECLARE_SIMPLE_TYPE(QemuPcieModel, QEMU_PCIE_MODEL)

struct QemuPcieModel {
    PCIDevice parent_obj;
    QemuPcieEndpoint endpoint;
    char *library;
    char *profile;
    char *binding;
    int64_t feedback_delay_ms;
    QemuPcieDevice device;
    QemuPcieDevice *parent_device;
    PCIDevice *siblings[HMP_FUNCTIONS];
};

static void unrealize(PCIDevice *pdev)
{
    QemuPcieModel *s = QEMU_PCIE_MODEL(pdev);

    if (!s->parent_device) {
        qemu_pcie_device_close(&s->device);
        for (unsigned i = 1; i < HMP_FUNCTIONS && s->siblings[i]; i++) {
            PCIDevice *other = g_steal_pointer(&s->siblings[i]);
            object_unparent(OBJECT(other));
            object_unref(other);
        }
    }
    qemu_pcie_endpoint_exit(&s->endpoint);
}

/* Like a physical slot, one declaration creates all its static functions.
 * Each gets a real PCIDevice, hence its own requester and interrupt state. */
static void realize_device(QemuPcieModel *s, HmpInput config, Error **errp)
{
    PCIDevice *pdev = PCI_DEVICE(s);
    QemuPcieDevice *dev = &s->device;

    if (!qemu_pcie_device_open(dev, s->library, config, errp)) {
        return;
    }
    if (dev->layout.count > 1 &&
        (PCI_FUNC(pdev->devfn) || !(pdev->cap_present & QEMU_PCI_CAP_MULTIFUNCTION))) {
        error_setg(errp, "multiple PCIe functions require function 0 and multifunction=on");
        goto fail;
    }
    if (!qemu_pcie_function_realize(&s->endpoint, pdev, dev, 0, errp)) {
        goto fail;
    }
    for (unsigned i = 1; i < dev->layout.count; i++) {
        PCIDevice *other = pci_new(pdev->devfn + i, TYPE_QEMU_PCIE_MODEL);

        s->siblings[i] = other;
        QEMU_PCIE_MODEL(other)->parent_device = dev;
        if (!qdev_realize(DEVICE(other), qdev_get_parent_bus(DEVICE(pdev)), errp)) {
            goto fail;
        }
    }
    if (qemu_pcie_requester_start(dev, errp)) {
        return;
    }
fail:
    unrealize(pdev);
}

static void realize(PCIDevice *pdev, Error **errp)
{
    QemuPcieModel *s = QEMU_PCIE_MODEL(pdev);
    HmpInput config;

    if (s->parent_device) {
        qemu_pcie_function_realize(&s->endpoint, pdev, s->parent_device,
                                   PCI_FUNC(pdev->devfn), errp);
        return;
    }
    if (!s->library || !s->profile) {
        error_setg(errp, "qemu-pcie-model requires model-lib and profile");
        return;
    }
    config = (HmpInput){ (const uint8_t *)s->profile, strlen(s->profile) };
    if (s->binding && !strcmp(s->binding, HMP_PCIE_ENDPOINT)) {
        realize_device(s, config, errp);
    } else if (!s->binding || !strcmp(s->binding, QEMU_PCIE_BINDING)) {
        qemu_pcie_endpoint_realize(&s->endpoint, pdev, s->library, config,
                                    s->feedback_delay_ms, errp);
    } else {
        error_setg(errp, "unsupported PCIe binding %s", s->binding);
    }
}

static void write_config(PCIDevice *pdev, uint32_t addr, uint32_t value, int len)
{
    qemu_pcie_endpoint_write_config(&QEMU_PCIE_MODEL(pdev)->endpoint,
                                    addr, value, len);
}

static void reset(DeviceState *d)
{
    qemu_pcie_endpoint_reset(&QEMU_PCIE_MODEL(d)->endpoint);
}

static const Property props[] = {
    DEFINE_PROP_STRING("model-lib", QemuPcieModel, library),
    DEFINE_PROP_STRING("profile", QemuPcieModel, profile),
    DEFINE_PROP_STRING("binding", QemuPcieModel, binding),
    DEFINE_PROP_INT64("feedback-delay-ms", QemuPcieModel, feedback_delay_ms, 10),
};

static const VMStateDescription vmstate_model = {
    .name = TYPE_QEMU_PCIE_MODEL, .unmigratable = 1,
};

static void class_init(ObjectClass *klass, const void *data)
{
    DeviceClass *dc = DEVICE_CLASS(klass);
    PCIDeviceClass *pc = PCI_DEVICE_CLASS(klass);

    pc->realize = realize;
    pc->exit = unrealize;
    pc->config_write = write_config;
    pc->vendor_id = PCI_VENDOR_ID_QEMU;
    pc->device_id = 0x0017;
    pc->class_id = PCI_CLASS_OTHERS;
    device_class_set_legacy_reset(dc, reset);
    dc->vmsd = &vmstate_model;
    device_class_set_props(dc, props);
}

static const TypeInfo model_types[] = {{
    .name = TYPE_QEMU_PCIE_MODEL, .parent = TYPE_PCI_DEVICE,
    .instance_size = sizeof(QemuPcieModel), .class_init = class_init,
    .interfaces = (const InterfaceInfo[]) { { INTERFACE_PCIE_DEVICE }, {} },
}};
DEFINE_TYPES(model_types)
