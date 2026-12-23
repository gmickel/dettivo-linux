// See shim.h. Includes parakeet.cpp's private headers from the pinned
// source tree; the build script points the compiler at them.
#include "shim.h"

#include "backend.hpp"
#include "ggml-backend.h"
#include "ggml_graph.hpp"

#include <cstdio>

#ifndef PARAKEET_SYS_SOURCE_VERSION
#define PARAKEET_SYS_SOURCE_VERSION "unknown"
#endif

extern "C" const char* parakeet_sys_backend_device_name(void) {
    return pk::global_backend().device_name();
}

extern "C" void parakeet_sys_set_num_threads(int n) {
    pk::set_num_threads(n);
}

extern "C" void parakeet_sys_shutdown_backend(void) {
    pk::shutdown_backend();
}

extern "C" const char* parakeet_sys_source_version(void) {
    return PARAKEET_SYS_SOURCE_VERSION;
}

extern "C" int parakeet_sys_best_gpu(char* name_buf, size_t name_cap, char* desc_buf,
                                     size_t desc_cap, int* is_discrete) {
    bool found = false;
    bool best_discrete = false;
    size_t best_total = 0;
    const char* best_name = "";
    const char* best_desc = "";

    const size_t count = ggml_backend_dev_count();
    for (size_t i = 0; i < count; ++i) {
        ggml_backend_dev_t dev = ggml_backend_dev_get(i);
        if (!dev) continue;
        const enum ggml_backend_dev_type kind = ggml_backend_dev_type(dev);
        if (kind != GGML_BACKEND_DEVICE_TYPE_GPU && kind != GGML_BACKEND_DEVICE_TYPE_IGPU) {
            continue;
        }
        const bool discrete = (kind == GGML_BACKEND_DEVICE_TYPE_GPU);
        size_t free_mem = 0;
        size_t total_mem = 0;
        ggml_backend_dev_memory(dev, &free_mem, &total_mem);
        const bool better = !found
            || (discrete && !best_discrete)
            || (discrete == best_discrete && total_mem > best_total);
        if (better) {
            found = true;
            best_discrete = discrete;
            best_total = total_mem;
            const char* n = ggml_backend_dev_name(dev);
            const char* d = ggml_backend_dev_description(dev);
            best_name = n ? n : "";
            best_desc = (d && d[0] != '\0') ? d : best_name;
        }
    }
    if (!found) {
        return 0;
    }
    if (name_buf && name_cap > 0) {
        std::snprintf(name_buf, name_cap, "%s", best_name);
    }
    if (desc_buf && desc_cap > 0) {
        std::snprintf(desc_buf, desc_cap, "%s", best_desc);
    }
    if (is_discrete) {
        *is_discrete = best_discrete ? 1 : 0;
    }
    return 1;
}
