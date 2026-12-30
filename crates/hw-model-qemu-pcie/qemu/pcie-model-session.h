#ifndef HW_MODEL_PCIE_MODEL_SESSION_H
#define HW_MODEL_PCIE_MODEL_SESSION_H

#include "hw_model_pipeline.h"
#include "qemu_pcie_model.h"
#include "endpoint-protocol.h"

typedef struct PcieModelSession PcieModelSession;

/* Externally serialized, synchronous calls may come from different threads.
 * The DSO session stays on its private thread from open through close. It
 * must not call back into the host. Only success publishes output. */
uint32_t pcie_model_session_open(PcieModelSession **out, const char *library,
                                 HmpInput config, QemuPcieBarSizes *sizes,
                                 char *error, size_t error_size);
uint32_t pcie_model_session_call(PcieModelSession *session,
                                 const QemuPcieEvent *event, QemuPcieReply *reply);
uint32_t pcie_endpoint_open(PcieModelSession **out, const char *library,
                            HmpInput config, HmpPcieLayout *resources,
                            char *error, size_t error_size);
uint32_t pcie_endpoint_call(PcieModelSession *session,
                            const HmpPcieMessage *input, HmpPcieMessage *output);
/* After fatal, only close is valid. Do not race close against any other use. */
void pcie_model_session_close(PcieModelSession *session);

#endif
