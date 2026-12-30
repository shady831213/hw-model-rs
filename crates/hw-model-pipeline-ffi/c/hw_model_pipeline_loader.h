#ifndef HW_MODEL_PIPELINE_LOADER_H
#define HW_MODEL_PIPELINE_LOADER_H

#include "hw_model_pipeline.h"

typedef struct HmpLoader HmpLoader;

/* One plugin handle and one matching dlopen reference. Open publishes *out
 * only on success; error is an optional diagnostic buffer (NULL, 0 is OK).
 * Calls and close follow the same ownership rules as the plugin ABI. */
uint32_t hmp_loader_open(HmpLoader **out, const char *library, const char *binding,
                        HmpInput config, HmpOutput *resources, char *error, size_t error_size);
uint32_t hmp_loader_call(HmpLoader *model, HmpInput event, HmpOutput *reply);
void hmp_loader_close(HmpLoader *model);

#endif
