#include "hw_model_pipeline_loader.h"
#include <assert.h>

int main(int argc, char **argv)
{
    assert(argc == 2);
    uint8_t init = 2, delta = 5, result = 0;
    HmpLoader *model = NULL;
    HmpInput config = {&init, 1}, event = {&delta, 1};
    HmpOutput resources = {NULL, 0, 91}, reply = {&result, 0, 92};

    assert(hmp_loader_open(&model, argv[1], "other", config, &resources,
                           NULL, 0) == HMP_REJECTED);
    assert(!model && resources.written == 91);
    assert(hmp_loader_open(&model, argv[1], "counter-v1", config, &resources,
                           NULL, 0) == HMP_SUCCESS);
    assert(model && resources.written == 0);
    assert(hmp_loader_call(model, event, &reply) == HMP_REJECTED);
    assert(reply.written == 92 && result == 0);
    reply.capacity = 1;
    assert(hmp_loader_call(model, event, &reply) == HMP_SUCCESS);
    assert(reply.written == 1 && result == 7);

    delta = 255;
    reply.written = 93;
    assert(hmp_loader_call(model, event, &reply) == HMP_FATAL);
    delta = 1;
    assert(hmp_loader_call(model, event, &reply) == HMP_FATAL);
    assert(reply.written == 93 && result == 7);
    hmp_loader_close(model);
    return 0;
}
