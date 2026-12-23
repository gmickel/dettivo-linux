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

extern "C" size_t parakeet_sys_gpu_count(void) {
    size_t gpus = 0;
    const size_t count = ggml_backend_dev_count();
    for (size_t i = 0; i < count; ++i) {
        ggml_backend_dev_t dev = ggml_backend_dev_get(i);
        if (!dev) continue;
        const enum ggml_backend_dev_type kind = ggml_backend_dev_type(dev);
        if (kind == GGML_BACKEND_DEVICE_TYPE_GPU || kind == GGML_BACKEND_DEVICE_TYPE_IGPU) {
            ++gpus;
        }
    }
    return gpus;
}

extern "C" int parakeet_sys_gpu_at(size_t index, char* name_buf, size_t name_cap,
                                   char* desc_buf, size_t desc_cap, int* is_discrete,
                                   uint64_t* total_mem) {
    size_t seen = 0;
    const size_t count = ggml_backend_dev_count();
    for (size_t i = 0; i < count; ++i) {
        ggml_backend_dev_t dev = ggml_backend_dev_get(i);
        if (!dev) continue;
        const enum ggml_backend_dev_type kind = ggml_backend_dev_type(dev);
        if (kind != GGML_BACKEND_DEVICE_TYPE_GPU && kind != GGML_BACKEND_DEVICE_TYPE_IGPU) {
            continue;
        }
        if (seen != index) {
            ++seen;
            continue;
        }
        size_t free_mem = 0;
        size_t total = 0;
        ggml_backend_dev_memory(dev, &free_mem, &total);
        const char* n = ggml_backend_dev_name(dev);
        const char* d = ggml_backend_dev_description(dev);
        const char* name = n ? n : "";
        const char* desc = (d && d[0] != '\0') ? d : name;
        if (name_buf && name_cap > 0) {
            std::snprintf(name_buf, name_cap, "%s", name);
        }
        if (desc_buf && desc_cap > 0) {
            std::snprintf(desc_buf, desc_cap, "%s", desc);
        }
        if (is_discrete) {
            *is_discrete = (kind == GGML_BACKEND_DEVICE_TYPE_GPU) ? 1 : 0;
        }
        if (total_mem) {
            *total_mem = static_cast<uint64_t>(total);
        }
        return 1;
    }
    return 0;
}
