// Comprehensive CUDA Runtime + Driver VMM + cuBLAS & WMMA Tensor Core + Pinned/Zero-Copy
// + Multi-Stream + CUDA Graphs + Multi-Thread stress verification for the Rust Nova Linux driver.
// Compiled with: nvcc -O2 -gencode arch=compute_86,code=sm_86 -gencode arch=compute_89,code=sm_89 check-cuda-full.cu -L/opt/cuda/lib64/stubs -lcublas -lcuda -lpthread -o check-cuda-full

#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <thread>
#include <unistd.h>
#include <vector>

#include <cuda.h>
#include <cuda_fp16.h>
#include <cuda_runtime.h>
#include <cublas_v2.h>
#include <mma.h>

#define CHECK_CU(expr) do { \
    CUresult _res = (expr); \
    if (_res != CUDA_SUCCESS) { \
        const char *_name = "UNKNOWN"; \
        cuGetErrorName(_res, &_name); \
        std::fprintf(stderr, "CUDA_FULL_ERROR line=%d call=%s cu=%d (%s)\n", \
                     __LINE__, #expr, (int)_res, _name ? _name : "?"); \
        std::exit(1); \
    } \
} while (0)

#define CHECK_CUDA(expr) do { \
    cudaError_t _err = (expr); \
    if (_err != cudaSuccess) { \
        std::fprintf(stderr, "CUDA_FULL_ERROR line=%d call=%s err=%d (%s)\n", \
                     __LINE__, #expr, (int)_err, cudaGetErrorString(_err)); \
        std::exit(1); \
    } \
} while (0)

#define CHECK_CUBLAS(expr) do { \
    cublasStatus_t _st = (expr); \
    if (_st != CUBLAS_STATUS_SUCCESS) { \
        std::fprintf(stderr, "CUDA_FULL_ERROR line=%d call=%s cublas=%d\n", \
                     __LINE__, #expr, (int)_st); \
        std::exit(1); \
    } \
} while (0)

__global__ void fill_pattern(uint32_t *dst, size_t n, uint32_t seed) {
    size_t idx = blockIdx.x * (size_t)blockDim.x + threadIdx.x;
    if (idx < n) {
        dst[idx] = (uint32_t)((idx * 2654435761ull) ^ seed);
    }
}

__global__ void axpy_u32(const uint32_t *src, uint32_t *dst, size_t n, uint32_t mul, uint32_t add) {
    size_t idx = blockIdx.x * (size_t)blockDim.x + threadIdx.x;
    if (idx < n) {
        dst[idx] = src[idx] * mul + add;
    }
}

__global__ void zero_copy_scale(const float *host_in, float *host_out, size_t n, float scale) {
    size_t idx = blockIdx.x * (size_t)blockDim.x + threadIdx.x;
    if (idx < n) {
        host_out[idx] = host_in[idx] * scale + 1.25f;
    }
}

static void step(const char *name) {
    std::printf("CUDA_FULL_STEP name=%s\n", name);
    std::fflush(stdout);
}

static void test_device_info() {
    step("device_info");
    int count = 0, drv = 0, rt = 0;
    CHECK_CUDA(cudaGetDeviceCount(&count));
    CHECK_CUDA(cudaDriverGetVersion(&drv));
    CHECK_CUDA(cudaRuntimeGetVersion(&rt));
    if (count < 1) {
        std::fprintf(stderr, "CUDA_FULL_ERROR no CUDA devices\n");
        std::exit(1);
    }
    CHECK_CUDA(cudaSetDevice(0));
    cudaDeviceProp prop{};
    CHECK_CUDA(cudaGetDeviceProperties(&prop, 0));
    int least = 0, greatest = 0;
    CHECK_CUDA(cudaDeviceGetStreamPriorityRange(&least, &greatest));
    size_t free_b = 0, total_b = 0;
    CHECK_CUDA(cudaMemGetInfo(&free_b, &total_b));
    std::printf("CUDA_FULL_DEVICE name=%s sm=%d.%d sms=%d drv=%d rt=%d free_mib=%zu total_mib=%zu prio=%d..%d\n",
                prop.name, prop.major, prop.minor, prop.multiProcessorCount, drv, rt,
                free_b >> 20, total_b >> 20, least, greatest);
    if (prop.major < 7 || prop.multiProcessorCount <= 0 || total_b < (1ull << 30)) {
        std::fprintf(stderr, "CUDA_FULL_ERROR unexpected device properties\n");
        std::exit(1);
    }
}

static void test_large_vram_and_reuse() {
    step("vram_alloc_reuse");
    const size_t mib = 1ull << 20;
    uint32_t *b0 = nullptr, *b1 = nullptr, *b2 = nullptr, *b3 = nullptr, *b4 = nullptr;
    CHECK_CUDA(cudaMalloc(&b0, 64 * mib));
    CHECK_CUDA(cudaMalloc(&b1, 64 * mib));
    CHECK_CUDA(cudaMalloc(&b2, 64 * mib));
    CHECK_CUDA(cudaMalloc(&b3, 64 * mib));
    CHECK_CUDA(cudaMalloc(&b4, 128 * mib));

    // Free alternating slots to force non-trivial reallocation and fragmentation.
    CHECK_CUDA(cudaFree(b1));
    CHECK_CUDA(cudaFree(b3));
    uint32_t *b5 = nullptr, *b6 = nullptr;
    CHECK_CUDA(cudaMalloc(&b5, 96 * mib));
    CHECK_CUDA(cudaMalloc(&b6, 160 * mib));

    const size_t n = (64 * mib) / sizeof(uint32_t);
    fill_pattern<<<(n + 255) / 256, 256>>>(b0, n, 0x1111u);
    fill_pattern<<<(n + 255) / 256, 256>>>(b5, n, 0x5555u);
    fill_pattern<<<(n + 255) / 256, 256>>>(b6, n, 0x6666u);
    CHECK_CUDA(cudaDeviceSynchronize());

    std::vector<uint32_t> head(1024), tail(1024);
    auto verify = [&](uint32_t *ptr, uint32_t seed) {
        CHECK_CUDA(cudaMemcpy(head.data(), ptr, head.size() * 4, cudaMemcpyDeviceToHost));
        CHECK_CUDA(cudaMemcpy(tail.data(), ptr + n - tail.size(), tail.size() * 4, cudaMemcpyDeviceToHost));
        for (size_t i = 0; i < head.size(); ++i) {
            uint32_t eh = (uint32_t)((i * 2654435761ull) ^ seed);
            size_t ti = n - tail.size() + i;
            uint32_t et = (uint32_t)((ti * 2654435761ull) ^ seed);
            if (head[i] != eh || tail[i] != et) {
                std::fprintf(stderr, "CUDA_FULL_ERROR vram mismatch seed=0x%x i=%zu\n", seed, i);
                std::exit(1);
            }
        }
    };
    verify(b0, 0x1111u);
    verify(b5, 0x5555u);
    verify(b6, 0x6666u);

    CHECK_CUDA(cudaFree(b0));
    CHECK_CUDA(cudaFree(b2));
    CHECK_CUDA(cudaFree(b4));
    CHECK_CUDA(cudaFree(b5));
    CHECK_CUDA(cudaFree(b6));
}

static void test_pinned_and_zerocopy() {
    step("pinned_zerocopy");
    const size_t n = 1 << 18; // 1 MiB of float
    float *h_in = nullptr, *h_out = nullptr;
    CHECK_CUDA(cudaHostAlloc(&h_in, n * sizeof(float), cudaHostAllocMapped));
    CHECK_CUDA(cudaHostAlloc(&h_out, n * sizeof(float), cudaHostAllocMapped));
    for (size_t i = 0; i < n; ++i) {
        h_in[i] = (float)(i % 97) * 0.5f;
        h_out[i] = -1.0f;
    }
    float *d_in = nullptr, *d_out = nullptr;
    CHECK_CUDA(cudaHostGetDevicePointer(&d_in, h_in, 0));
    CHECK_CUDA(cudaHostGetDevicePointer(&d_out, h_out, 0));
    zero_copy_scale<<<(n + 255) / 256, 256>>>(d_in, d_out, n, 3.0f);
    CHECK_CUDA(cudaDeviceSynchronize());
    for (size_t i = 0; i < n; ++i) {
        float expected = ((float)(i % 97) * 0.5f) * 3.0f + 1.25f;
        if (std::fabs(h_out[i] - expected) > 1e-5f) {
            std::fprintf(stderr, "CUDA_FULL_ERROR zerocopy mismatch i=%zu got=%f exp=%f\n", i, h_out[i], expected);
            std::exit(1);
        }
    }
    CHECK_CUDA(cudaFreeHost(h_in));
    CHECK_CUDA(cudaFreeHost(h_out));

    // Also test cudaHostRegister / cudaHostUnregister on a 4 MiB page-aligned buffer.
    const size_t rn = 1 << 20; // 4 MiB u32
    void *raw = nullptr;
    if (posix_memalign(&raw, 4096, rn * sizeof(uint32_t)) != 0 || !raw) {
        std::fprintf(stderr, "CUDA_FULL_ERROR posix_memalign failed\n");
        std::exit(1);
    }
    auto *reg = static_cast<uint32_t *>(raw);
    for (size_t i = 0; i < rn; ++i) reg[i] = (uint32_t)(i ^ 0x5a5a5a5au);
    CHECK_CUDA(cudaHostRegister(reg, rn * sizeof(uint32_t), cudaHostRegisterDefault));
    uint32_t *d_buf = nullptr, *d_res = nullptr;
    CHECK_CUDA(cudaMalloc(&d_buf, rn * sizeof(uint32_t)));
    CHECK_CUDA(cudaMalloc(&d_res, rn * sizeof(uint32_t)));
    cudaStream_t st = nullptr;
    CHECK_CUDA(cudaStreamCreate(&st));
    CHECK_CUDA(cudaMemcpyAsync(d_buf, reg, rn * sizeof(uint32_t), cudaMemcpyHostToDevice, st));
    axpy_u32<<<(rn + 255) / 256, 256, 0, st>>>(d_buf, d_res, rn, 5u, 17u);
    CHECK_CUDA(cudaMemcpyAsync(reg, d_res, rn * sizeof(uint32_t), cudaMemcpyDeviceToHost, st));
    CHECK_CUDA(cudaStreamSynchronize(st));
    for (size_t i = 0; i < rn; ++i) {
        uint32_t expected = ((uint32_t)(i ^ 0x5a5a5a5au)) * 5u + 17u;
        if (reg[i] != expected) {
            std::fprintf(stderr, "CUDA_FULL_ERROR host_register mismatch i=%zu got=%u exp=%u\n", i, reg[i], expected);
            std::exit(1);
        }
    }
    CHECK_CUDA(cudaStreamDestroy(st));
    CHECK_CUDA(cudaFree(d_buf));
    CHECK_CUDA(cudaFree(d_res));
    CHECK_CUDA(cudaHostUnregister(reg));
    std::free(raw);
}

static void test_multistream_events() {
    step("multistream_events");
    int least = 0, greatest = 0;
    CHECK_CUDA(cudaDeviceGetStreamPriorityRange(&least, &greatest));
    constexpr int S = 4;
    const size_t n = 1 << 17;
    cudaStream_t streams[S]{};
    cudaEvent_t start[S]{}, mid[S]{}, done[S]{};
    uint32_t *h_in[S]{}, *h_out[S]{}, *d_a[S]{}, *d_b[S]{}, *d_c[S]{};

    for (int s = 0; s < S; ++s) {
        int prio = (s < 2) ? greatest : least;
        CHECK_CUDA(cudaStreamCreateWithPriority(&streams[s], cudaStreamNonBlocking, prio));
        CHECK_CUDA(cudaEventCreate(&start[s]));
        CHECK_CUDA(cudaEventCreate(&mid[s]));
        CHECK_CUDA(cudaEventCreate(&done[s]));
        CHECK_CUDA(cudaHostAlloc(&h_in[s], n * 4, cudaHostAllocDefault));
        CHECK_CUDA(cudaHostAlloc(&h_out[s], n * 4, cudaHostAllocDefault));
        CHECK_CUDA(cudaMalloc(&d_a[s], n * 4));
        CHECK_CUDA(cudaMalloc(&d_b[s], n * 4));
        CHECK_CUDA(cudaMalloc(&d_c[s], n * 4));
        for (size_t i = 0; i < n; ++i) h_in[s][i] = (uint32_t)(i + s * 1000u + 7u);
    }

    for (int s = 0; s < S; ++s) {
        CHECK_CUDA(cudaEventRecord(start[s], streams[s]));
        CHECK_CUDA(cudaMemcpyAsync(d_a[s], h_in[s], n * 4, cudaMemcpyHostToDevice, streams[s]));
        axpy_u32<<<(n + 255) / 256, 256, 0, streams[s]>>>(d_a[s], d_b[s], n, 3u, (uint32_t)(s + 1));
        CHECK_CUDA(cudaEventRecord(mid[s], streams[s]));
    }
    // Cross-stream event dependencies + D2D + second stage + D2H.
    for (int s = 0; s < S; ++s) {
        int prev = (s + S - 1) % S;
        CHECK_CUDA(cudaStreamWaitEvent(streams[s], mid[prev], 0));
        CHECK_CUDA(cudaMemcpyAsync(d_c[s], d_b[prev], n * 4, cudaMemcpyDeviceToDevice, streams[s]));
        axpy_u32<<<(n + 255) / 256, 256, 0, streams[s]>>>(d_c[s], d_a[s], n, 7u, 11u);
        CHECK_CUDA(cudaMemcpyAsync(h_out[s], d_a[s], n * 4, cudaMemcpyDeviceToHost, streams[s]));
        CHECK_CUDA(cudaEventRecord(done[s], streams[s]));
    }
    for (int s = 0; s < S; ++s) {
        CHECK_CUDA(cudaEventSynchronize(done[s]));
        float ms = 0.0f;
        CHECK_CUDA(cudaEventElapsedTime(&ms, start[s], done[s]));
        if (!(ms >= 0.0f && ms < 30000.0f)) {
            std::fprintf(stderr, "CUDA_FULL_ERROR bad event elapsed=%f\n", ms);
            std::exit(1);
        }
        int prev = (s + S - 1) % S;
        for (size_t i = 0; i < n; ++i) {
            uint32_t v0 = (uint32_t)(i + prev * 1000u + 7u);
            uint32_t v1 = v0 * 3u + (uint32_t)(prev + 1);
            uint32_t exp = v1 * 7u + 11u;
            if (h_out[s][i] != exp) {
                std::fprintf(stderr, "CUDA_FULL_ERROR stream=%d i=%zu got=%u exp=%u\n", s, i, h_out[s][i], exp);
                std::exit(1);
            }
        }
        CHECK_CUDA(cudaEventDestroy(start[s]));
        CHECK_CUDA(cudaEventDestroy(mid[s]));
        CHECK_CUDA(cudaEventDestroy(done[s]));
        CHECK_CUDA(cudaStreamDestroy(streams[s]));
        CHECK_CUDA(cudaFreeHost(h_in[s]));
        CHECK_CUDA(cudaFreeHost(h_out[s]));
        CHECK_CUDA(cudaFree(d_a[s]));
        CHECK_CUDA(cudaFree(d_b[s]));
        CHECK_CUDA(cudaFree(d_c[s]));
    }
}

static void test_cublas_tensor_cores() {
    step("cublas_tensor_cores");
    cublasHandle_t handle = nullptr;
    CHECK_CUBLAS(cublasCreate(&handle));

    constexpr int M = 256, N = 256, K = 256;
    std::vector<float> hA(M * K), hB(K * N), hC(M * N, 0.0f), ref(M * N, 0.0f);
    std::vector<__half> hAh(M * K), hBh(K * N), hCh(M * N);
    for (int i = 0; i < M * K; ++i) {
        float v = ((i * 17) % 19 - 9) * 0.0625f;
        hA[i] = v;
        hAh[i] = __float2half(v);
    }
    for (int i = 0; i < K * N; ++i) {
        float v = ((i * 31) % 17 - 8) * 0.0625f;
        hB[i] = v;
        hBh[i] = __float2half(v);
    }
    // Column-major reference C = A * B.
    for (int col = 0; col < N; ++col) {
        for (int row = 0; row < M; ++row) {
            float sum = 0.0f;
            for (int k = 0; k < K; ++k) {
                sum += hA[row + k * M] * hB[k + col * K];
            }
            ref[row + col * M] = sum;
        }
    }

    // 1. FP32 SGEMM
    float *dA = nullptr, *dB = nullptr, *dC = nullptr;
    CHECK_CUDA(cudaMalloc(&dA, M * K * sizeof(float)));
    CHECK_CUDA(cudaMalloc(&dB, K * N * sizeof(float)));
    CHECK_CUDA(cudaMalloc(&dC, M * N * sizeof(float)));
    CHECK_CUDA(cudaMemcpy(dA, hA.data(), M * K * sizeof(float), cudaMemcpyHostToDevice));
    CHECK_CUDA(cudaMemcpy(dB, hB.data(), K * N * sizeof(float), cudaMemcpyHostToDevice));
    float alpha = 1.0f, beta = 0.0f;
    CHECK_CUBLAS(cublasSgemm(handle, CUBLAS_OP_N, CUBLAS_OP_N, M, N, K, &alpha, dA, M, dB, K, &beta, dC, M));
    CHECK_CUDA(cudaMemcpy(hC.data(), dC, M * N * sizeof(float), cudaMemcpyDeviceToHost));
    float max_err_fp32 = 0.0f;
    for (int i = 0; i < M * N; ++i) max_err_fp32 = std::fmax(max_err_fp32, std::fabs(hC[i] - ref[i]));
    if (max_err_fp32 > 1e-3f) {
        std::fprintf(stderr, "CUDA_FULL_ERROR cublasSgemm max_err=%f\n", max_err_fp32);
        std::exit(1);
    }
    CHECK_CUDA(cudaFree(dA));
    CHECK_CUDA(cudaFree(dB));
    CHECK_CUDA(cudaFree(dC));

    // 2. FP16 Tensor Core GEMM (cublasGemmEx + CUBLAS_GEMM_DEFAULT_TENSOR_OP)
    __half *dAh = nullptr, *dBh = nullptr, *dCh = nullptr;
    CHECK_CUDA(cudaMalloc(&dAh, M * K * sizeof(__half)));
    CHECK_CUDA(cudaMalloc(&dBh, K * N * sizeof(__half)));
    CHECK_CUDA(cudaMalloc(&dCh, M * N * sizeof(__half)));
    CHECK_CUDA(cudaMemcpy(dAh, hAh.data(), M * K * sizeof(__half), cudaMemcpyHostToDevice));
    CHECK_CUDA(cudaMemcpy(dBh, hBh.data(), K * N * sizeof(__half), cudaMemcpyHostToDevice));
    CHECK_CUBLAS(cublasGemmEx(handle, CUBLAS_OP_N, CUBLAS_OP_N, M, N, K,
                              &alpha,
                              dAh, CUDA_R_16F, M,
                              dBh, CUDA_R_16F, K,
                              &beta,
                              dCh, CUDA_R_16F, M,
                              CUBLAS_COMPUTE_32F, CUBLAS_GEMM_DEFAULT_TENSOR_OP));
    CHECK_CUDA(cudaMemcpy(hCh.data(), dCh, M * N * sizeof(__half), cudaMemcpyDeviceToHost));
    float max_err_fp16 = 0.0f;
    for (int i = 0; i < M * N; ++i) {
        max_err_fp16 = std::fmax(max_err_fp16, std::fabs(__half2float(hCh[i]) - ref[i]));
    }
    if (max_err_fp16 > 5e-2f) {
        std::fprintf(stderr, "CUDA_FULL_ERROR cublasGemmEx FP16 max_err=%f\n", max_err_fp16);
        std::exit(1);
    }
    std::printf("CUDA_FULL_CUBLAS sgemm_err=%.6f fp16_tc_err=%.6f\n", max_err_fp32, max_err_fp16);
    CHECK_CUDA(cudaFree(dAh));
    CHECK_CUDA(cudaFree(dBh));
    CHECK_CUDA(cudaFree(dCh));
    CHECK_CUBLAS(cublasDestroy(handle));
}

static void test_cuda_graphs() {
    step("cuda_graphs");
    const size_t n = 1 << 16;
    uint32_t *d_a = nullptr, *d_b = nullptr;
    CHECK_CUDA(cudaMalloc(&d_a, n * 4));
    CHECK_CUDA(cudaMalloc(&d_b, n * 4));
    cudaStream_t st = nullptr;
    CHECK_CUDA(cudaStreamCreate(&st));

    // Seed initial buffer: d_a[i] = i
    std::vector<uint32_t> host(n);
    for (size_t i = 0; i < n; ++i) host[i] = (uint32_t)i;
    CHECK_CUDA(cudaMemcpy(d_a, host.data(), n * 4, cudaMemcpyHostToDevice));

    // Capture: d_b = d_a * 2 + 1; d_a = d_b (D2D copy)
    cudaGraph_t graph = nullptr;
    cudaGraphExec_t exec = nullptr;
    CHECK_CUDA(cudaStreamBeginCapture(st, cudaStreamCaptureModeGlobal));
    axpy_u32<<<(n + 255) / 256, 256, 0, st>>>(d_a, d_b, n, 2u, 1u);
    CHECK_CUDA(cudaMemcpyAsync(d_a, d_b, n * 4, cudaMemcpyDeviceToDevice, st));
    CHECK_CUDA(cudaStreamEndCapture(st, &graph));
    CHECK_CUDA(cudaGraphInstantiate(&exec, graph, nullptr, nullptr, 0));

    constexpr int REPLAYS = 16;
    for (int r = 0; r < REPLAYS; ++r) {
        CHECK_CUDA(cudaGraphLaunch(exec, st));
    }
    CHECK_CUDA(cudaStreamSynchronize(st));
    CHECK_CUDA(cudaMemcpy(host.data(), d_a, n * 4, cudaMemcpyDeviceToHost));
    for (size_t i = 0; i < n; ++i) {
        uint32_t v = (uint32_t)i;
        for (int r = 0; r < REPLAYS; ++r) v = v * 2u + 1u;
        if (host[i] != v) {
            std::fprintf(stderr, "CUDA_FULL_ERROR graph mismatch i=%zu got=%u exp=%u\n", i, host[i], v);
            std::exit(1);
        }
    }
    CHECK_CUDA(cudaGraphExecDestroy(exec));
    CHECK_CUDA(cudaGraphDestroy(graph));
    CHECK_CUDA(cudaStreamDestroy(st));
    CHECK_CUDA(cudaFree(d_a));
    CHECK_CUDA(cudaFree(d_b));
}

static void test_multithread_churn() {
    step("multithread_churn");
    constexpr int THREADS = 4;
    constexpr int ROUNDS = 12;
    std::vector<std::thread> workers;
    for (int t = 0; t < THREADS; ++t) {
        workers.emplace_back([t]() {
            CHECK_CUDA(cudaSetDevice(0));
            const size_t n = 4096;
            std::vector<uint32_t> h(n);
            for (int r = 0; r < ROUNDS; ++r) {
                cudaStream_t st = nullptr;
                uint32_t *d = nullptr;
                CHECK_CUDA(cudaStreamCreate(&st));
                CHECK_CUDA(cudaMalloc(&d, n * 4));
                uint32_t seed = (uint32_t)((t + 1) * 100 + r);
                fill_pattern<<<(n + 255) / 256, 256, 0, st>>>(d, n, seed);
                CHECK_CUDA(cudaMemcpyAsync(h.data(), d, n * 4, cudaMemcpyDeviceToHost, st));
                CHECK_CUDA(cudaStreamSynchronize(st));
                for (size_t i = 0; i < n; ++i) {
                    uint32_t exp = (uint32_t)((i * 2654435761ull) ^ seed);
                    if (h[i] != exp) {
                        std::fprintf(stderr, "CUDA_FULL_ERROR mt mismatch t=%d r=%d i=%zu\n", t, r, i);
                        std::exit(1);
                    }
                }
                CHECK_CUDA(cudaFree(d));
                CHECK_CUDA(cudaStreamDestroy(st));
            }
        });
    }
    for (auto &w : workers) w.join();
}

__global__ void wmma_gemm_16x16(const __half *a, const __half *b, float *c) {
    using namespace nvcuda;
    wmma::fragment<wmma::matrix_a, 16, 16, 16, __half, wmma::row_major> a_frag;
    wmma::fragment<wmma::matrix_b, 16, 16, 16, __half, wmma::col_major> b_frag;
    wmma::fragment<wmma::accumulator, 16, 16, 16, float> c_frag;
    wmma::fill_fragment(c_frag, 0.0f);
    wmma::load_matrix_sync(a_frag, a, 16);
    wmma::load_matrix_sync(b_frag, b, 16);
    wmma::mma_sync(c_frag, a_frag, b_frag, c_frag);
    wmma::store_matrix_sync(c, c_frag, 16, wmma::mem_row_major);
}

static void test_vmm_explicit() {
    step("vmm_explicit");
    CUmemAllocationProp prop = {};
    prop.type = CU_MEM_ALLOCATION_TYPE_PINNED;
    prop.location.type = CU_MEM_LOCATION_TYPE_DEVICE;
    prop.location.id = 0;

    size_t gran = 0;
    CHECK_CU(cuMemGetAllocationGranularity(&gran, &prop, CU_MEM_ALLOC_GRANULARITY_MINIMUM));
    if (gran == 0 || (gran & (gran - 1)) != 0) {
        std::fprintf(stderr, "CUDA_FULL_ERROR bad vmm granularity=%zu\n", gran);
        std::exit(1);
    }
    const size_t bytes = gran * 2;
    CUmemGenericAllocationHandle h0 = 0, h1 = 0;
    CHECK_CU(cuMemCreate(&h0, gran, &prop, 0));
    CHECK_CU(cuMemCreate(&h1, gran, &prop, 0));

    CUdeviceptr base = 0;
    CHECK_CU(cuMemAddressReserve(&base, bytes, gran, 0, 0));
    CHECK_CU(cuMemMap(base, gran, 0, h0, 0));
    CHECK_CU(cuMemMap(base + gran, gran, 0, h1, 0));

    CUmemAccessDesc access = {};
    access.location.type = CU_MEM_LOCATION_TYPE_DEVICE;
    access.location.id = 0;
    access.flags = CU_MEM_ACCESS_FLAGS_PROT_READWRITE;
    CHECK_CU(cuMemSetAccess(base, bytes, &access, 1));

    const size_t n = bytes / sizeof(uint32_t);
    fill_pattern<<<(n + 255) / 256, 256>>>(reinterpret_cast<uint32_t *>(base), n, 0x51a7c0deu);
    CHECK_CUDA(cudaDeviceSynchronize());

    std::vector<uint32_t> host(n);
    CHECK_CUDA(cudaMemcpy(host.data(), reinterpret_cast<void *>(base), bytes, cudaMemcpyDeviceToHost));
    for (size_t i = 0; i < n; i += 257) {
        uint32_t exp = (uint32_t)((i * 2654435761ull) ^ 0x51a7c0deu);
        if (host[i] != exp) {
            std::fprintf(stderr, "CUDA_FULL_ERROR vmm mismatch i=%zu got=%u exp=%u\n", i, host[i], exp);
            std::exit(1);
        }
    }
    std::printf("CUDA_FULL_VMM gran_kib=%zu mapped_mib=%zu\n", gran >> 10, bytes >> 20);
    CHECK_CU(cuMemUnmap(base, bytes));
    CHECK_CU(cuMemRelease(h0));
    CHECK_CU(cuMemRelease(h1));
    CHECK_CU(cuMemAddressFree(base, bytes));
}

static void test_wmma_tensor_cores() {
    step("wmma_tensor_cores");
    constexpr int D = 16;
    std::vector<__half> hA(D * D), hB(D * D);
    std::vector<float> ref(D * D, 0.0f), out(D * D, 0.0f);
    for (int r = 0; r < D; ++r) {
        for (int c = 0; c < D; ++c) {
            float va = ((r * 3 + c) % 7 - 3) * 0.25f;
            float vb = ((r + c * 5) % 9 - 4) * 0.25f;
            hA[r * D + c] = __float2half(va);
            hB[c * D + r] = __float2half(vb); // col_major
        }
    }
    for (int r = 0; r < D; ++r) {
        for (int c = 0; c < D; ++c) {
            float sum = 0.0f;
            for (int k = 0; k < D; ++k) {
                sum += __half2float(hA[r * D + k]) * __half2float(hB[c * D + k]);
            }
            ref[r * D + c] = sum;
        }
    }
    __half *dA = nullptr, *dB = nullptr;
    float *dC = nullptr;
    CHECK_CUDA(cudaMalloc(&dA, D * D * sizeof(__half)));
    CHECK_CUDA(cudaMalloc(&dB, D * D * sizeof(__half)));
    CHECK_CUDA(cudaMalloc(&dC, D * D * sizeof(float)));
    CHECK_CUDA(cudaMemcpy(dA, hA.data(), D * D * sizeof(__half), cudaMemcpyHostToDevice));
    CHECK_CUDA(cudaMemcpy(dB, hB.data(), D * D * sizeof(__half), cudaMemcpyHostToDevice));
    wmma_gemm_16x16<<<1, 32>>>(dA, dB, dC);
    CHECK_CUDA(cudaDeviceSynchronize());
    CHECK_CUDA(cudaMemcpy(out.data(), dC, D * D * sizeof(float), cudaMemcpyDeviceToHost));
    float max_err = 0.0f;
    for (int i = 0; i < D * D; ++i) max_err = std::fmax(max_err, std::fabs(out[i] - ref[i]));
    if (max_err > 1e-4f) {
        std::fprintf(stderr, "CUDA_FULL_ERROR wmma max_err=%f\n", max_err);
        std::exit(1);
    }
    std::printf("CUDA_FULL_WMMA max_err=%.6f\n", max_err);
    CHECK_CUDA(cudaFree(dA));
    CHECK_CUDA(cudaFree(dB));
    CHECK_CUDA(cudaFree(dC));
}

__global__ void empty_noop() {}

__global__ void measure_sm_clock(uint64_t *cycles_out, int iters) {
    uint64_t t0 = clock64();
    uint32_t x = threadIdx.x + 1u;
    for (int i = 0; i < iters; ++i) {
        x = x * 1664525u + 1013904223u;
    }
    uint64_t t1 = clock64();
    if (threadIdx.x == 0 && blockIdx.x == 0) {
        cycles_out[0] = t1 - t0;
        cycles_out[1] = x;
    }
}

__global__ void stream_read_f4(const float4 *src, float *out, size_t n) {
    size_t idx = blockIdx.x * (size_t)blockDim.x + threadIdx.x;
    size_t stride = (size_t)gridDim.x * blockDim.x;
    float acc = 0.0f;
    for (size_t i = idx; i < n; i += stride) {
        float4 v = src[i];
        acc += v.x + v.y + v.z + v.w;
    }
    if (threadIdx.x == 0) out[blockIdx.x] = acc;
}

__global__ void tlb_stride_read(const uint32_t *src, uint32_t *out, size_t pages, int passes) {
    size_t tid = blockIdx.x * (size_t)blockDim.x + threadIdx.x;
    size_t total = (size_t)gridDim.x * blockDim.x;
    uint32_t acc = 0;
    for (int p = 0; p < passes; ++p) {
        for (size_t pg = tid; pg < pages; pg += total) {
            // 64 KiB = 16384 uint32_t stride, touching every 64 KiB page.
            acc ^= src[pg * 16384ull + ((p * 17u + tid) & 63u)];
        }
    }
    if (tid < 256) out[tid] = acc;
}

static void run_perf_diag() {
    int sm_khz = 0, mem_khz = 0;
    CHECK_CUDA(cudaDeviceGetAttribute(&sm_khz, cudaDevAttrClockRate, 0));
    CHECK_CUDA(cudaDeviceGetAttribute(&mem_khz, cudaDevAttrMemoryClockRate, 0));

    cudaStream_t st = nullptr;
    CHECK_CUDA(cudaStreamCreate(&st));
    cudaEvent_t ev0 = nullptr, ev1 = nullptr;
    CHECK_CUDA(cudaEventCreate(&ev0));
    CHECK_CUDA(cudaEventCreate(&ev1));

    // 1. Streaming VRAM bandwidth (128 MiB).
    const size_t bw_bytes = 128ull << 20;
    float4 *d_buf = nullptr;
    float *d_out = nullptr;
    CHECK_CUDA(cudaMalloc(&d_buf, bw_bytes));
    CHECK_CUDA(cudaMalloc(&d_out, 1024 * sizeof(float)));
    CHECK_CUDA(cudaMemsetAsync(d_buf, 0x3f, bw_bytes, st));
    CHECK_CUDA(cudaStreamSynchronize(st));
    const size_t bw_n = bw_bytes / sizeof(float4);
    for (int i = 0; i < 5; ++i) stream_read_f4<<<208, 256, 0, st>>>(d_buf, d_out, bw_n);
    CHECK_CUDA(cudaEventRecord(ev0, st));
    for (int i = 0; i < 20; ++i) stream_read_f4<<<208, 256, 0, st>>>(d_buf, d_out, bw_n);
    CHECK_CUDA(cudaEventRecord(ev1, st));
    CHECK_CUDA(cudaEventSynchronize(ev1));
    float bw_ms = 0.0f;
    CHECK_CUDA(cudaEventElapsedTime(&bw_ms, ev0, ev1));
    double bw_gbps = (20.0 * (double)bw_bytes) / ((double)bw_ms * 1e6);

    // 2. TLB stride read across 2048 x 64 KiB pages (128 MiB).
    uint32_t *d_tlb_out = nullptr;
    CHECK_CUDA(cudaMalloc(&d_tlb_out, 256 * sizeof(uint32_t)));
    for (int i = 0; i < 3; ++i) tlb_stride_read<<<16, 128, 0, st>>>(reinterpret_cast<uint32_t *>(d_buf), d_tlb_out, 2048, 32);
    CHECK_CUDA(cudaEventRecord(ev0, st));
    for (int i = 0; i < 20; ++i) tlb_stride_read<<<16, 128, 0, st>>>(reinterpret_cast<uint32_t *>(d_buf), d_tlb_out, 2048, 32);
    CHECK_CUDA(cudaEventRecord(ev1, st));
    CHECK_CUDA(cudaEventSynchronize(ev1));
    float tlb_ms = 0.0f;
    CHECK_CUDA(cudaEventElapsedTime(&tlb_ms, ev0, ev1));

    // 3. Empty 10-kernel CUDA Graph launch + stream sync latency.
    cudaGraph_t g_empty = nullptr;
    cudaGraphExec_t ge_empty = nullptr;
    CHECK_CUDA(cudaStreamBeginCapture(st, cudaStreamCaptureModeGlobal));
    for (int k = 0; k < 10; ++k) empty_noop<<<1, 32, 0, st>>>();
    CHECK_CUDA(cudaStreamEndCapture(st, &g_empty));
    CHECK_CUDA(cudaGraphInstantiate(&ge_empty, g_empty, nullptr, nullptr, 0));
    for (int i = 0; i < 10; ++i) {
        CHECK_CUDA(cudaGraphLaunch(ge_empty, st));
        CHECK_CUDA(cudaStreamSynchronize(st));
    }
    auto t0 = std::chrono::steady_clock::now();
    constexpr int EMPTY_ITERS = 200;
    for (int i = 0; i < EMPTY_ITERS; ++i) {
        CHECK_CUDA(cudaGraphLaunch(ge_empty, st));
        CHECK_CUDA(cudaStreamSynchronize(st));
    }
    auto t1 = std::chrono::steady_clock::now();
    double empty_us = std::chrono::duration<double, std::micro>(t1 - t0).count() / EMPTY_ITERS;

    // 4. 30-layer Graph reading ~105 MiB total (3.5 MiB/layer), wall vs GPU time.
    cudaGraph_t g_dec = nullptr;
    cudaGraphExec_t ge_dec = nullptr;
    const size_t layer_f4 = (3584ull << 10) / sizeof(float4); // 3.5 MiB
    CHECK_CUDA(cudaStreamBeginCapture(st, cudaStreamCaptureModeGlobal));
    for (int l = 0; l < 30; ++l) {
        stream_read_f4<<<52, 256, 0, st>>>(d_buf + (size_t)l * layer_f4, d_out, layer_f4);
    }
    CHECK_CUDA(cudaStreamEndCapture(st, &g_dec));
    CHECK_CUDA(cudaGraphInstantiate(&ge_dec, g_dec, nullptr, nullptr, 0));
    for (int i = 0; i < 5; ++i) {
        CHECK_CUDA(cudaGraphLaunch(ge_dec, st));
        CHECK_CUDA(cudaStreamSynchronize(st));
    }
    auto d0 = std::chrono::steady_clock::now();
    float gpu_sum_ms = 0.0f;
    constexpr int DEC_ITERS = 47;
    for (int i = 0; i < DEC_ITERS; ++i) {
        CHECK_CUDA(cudaEventRecord(ev0, st));
        CHECK_CUDA(cudaGraphLaunch(ge_dec, st));
        CHECK_CUDA(cudaEventRecord(ev1, st));
        CHECK_CUDA(cudaStreamSynchronize(st));
        float m = 0.0f;
        CHECK_CUDA(cudaEventElapsedTime(&m, ev0, ev1));
        gpu_sum_ms += m;
    }
    auto d1 = std::chrono::steady_clock::now();
    double dec_wall_us = std::chrono::duration<double, std::micro>(d1 - d0).count() / DEC_ITERS;
    double dec_gpu_us = (gpu_sum_ms * 1000.0) / DEC_ITERS;

    // 5. Actual hardware SM clock via clock64() / cudaEventElapsedTime.
    uint64_t *d_cyc = nullptr;
    uint64_t h_cyc[2] = {0, 0};
    CHECK_CUDA(cudaMalloc(&d_cyc, 2 * sizeof(uint64_t)));
    measure_sm_clock<<<26, 256, 0, st>>>(d_cyc, 200000);
    CHECK_CUDA(cudaStreamSynchronize(st));
    CHECK_CUDA(cudaEventRecord(ev0, st));
    measure_sm_clock<<<26, 256, 0, st>>>(d_cyc, 2000000);
    CHECK_CUDA(cudaEventRecord(ev1, st));
    CHECK_CUDA(cudaEventSynchronize(ev1));
    float clk_ms = 0.0f;
    CHECK_CUDA(cudaEventElapsedTime(&clk_ms, ev0, ev1));
    CHECK_CUDA(cudaMemcpy(h_cyc, d_cyc, 2 * sizeof(uint64_t), cudaMemcpyDeviceToHost));
    double actual_sm_mhz = (clk_ms > 0.0f) ? ((double)h_cyc[0] / ((double)clk_ms * 1000.0)) : 0.0;
    CHECK_CUDA(cudaFree(d_cyc));

    std::printf("CUDA_FULL_PERF sm_mhz=%d actual_sm_mhz=%.1f mem_mhz=%d bw_gbps=%.2f tlb_us=%.1f empty_graph_us=%.1f dec30_wall_us=%.1f dec30_gpu_us=%.1f\n",
                sm_khz / 1000, actual_sm_mhz, mem_khz / 1000, bw_gbps, (tlb_ms * 1000.0) / 20.0,
                empty_us, dec_wall_us, dec_gpu_us);
    std::fflush(stdout);

    CHECK_CUDA(cudaGraphExecDestroy(ge_dec));
    CHECK_CUDA(cudaGraphDestroy(g_dec));
    CHECK_CUDA(cudaGraphExecDestroy(ge_empty));
    CHECK_CUDA(cudaGraphDestroy(g_empty));
    CHECK_CUDA(cudaFree(d_tlb_out));
    CHECK_CUDA(cudaFree(d_out));
    CHECK_CUDA(cudaFree(d_buf));
    CHECK_CUDA(cudaEventDestroy(ev1));
    CHECK_CUDA(cudaEventDestroy(ev0));
    CHECK_CUDA(cudaStreamDestroy(st));
}

static void send_fd_over_unix(int sock, int fd) {
    char dummy = 'I';
    struct iovec iov = {&dummy, 1};
    union {
        char buf[CMSG_SPACE(sizeof(int))];
        struct cmsghdr align;
    } u{};
    struct msghdr msg{};
    msg.msg_iov = &iov;
    msg.msg_iovlen = 1;
    msg.msg_control = u.buf;
    msg.msg_controllen = sizeof(u.buf);
    struct cmsghdr *cmsg = CMSG_FIRSTHDR(&msg);
    cmsg->cmsg_level = SOL_SOCKET;
    cmsg->cmsg_type = SCM_RIGHTS;
    cmsg->cmsg_len = CMSG_LEN(sizeof(int));
    std::memcpy(CMSG_DATA(cmsg), &fd, sizeof(int));
    if (sendmsg(sock, &msg, 0) != 1) {
        std::fprintf(stderr, "CUDA_FULL_ERROR sendmsg SCM_RIGHTS failed\n");
        std::exit(1);
    }
}

static int recv_fd_over_unix(int sock) {
    char dummy = 0;
    struct iovec iov = {&dummy, 1};
    union {
        char buf[CMSG_SPACE(sizeof(int))];
        struct cmsghdr align;
    } u{};
    struct msghdr msg{};
    msg.msg_iov = &iov;
    msg.msg_iovlen = 1;
    msg.msg_control = u.buf;
    msg.msg_controllen = sizeof(u.buf);
    if (recvmsg(sock, &msg, 0) != 1) {
        std::fprintf(stderr, "CUDA_FULL_ERROR recvmsg SCM_RIGHTS failed\n");
        std::exit(1);
    }
    struct cmsghdr *cmsg = CMSG_FIRSTHDR(&msg);
    if (!cmsg || cmsg->cmsg_level != SOL_SOCKET || cmsg->cmsg_type != SCM_RIGHTS) {
        std::fprintf(stderr, "CUDA_FULL_ERROR missing SCM_RIGHTS control message\n");
        std::exit(1);
    }
    int fd = -1;
    std::memcpy(&fd, CMSG_DATA(cmsg), sizeof(int));
    return fd;
}

static int run_ipc_child(int sock) {
    CHECK_CUDA(cudaSetDevice(0));
    int fd = recv_fd_over_unix(sock);
    size_t bytes = 0;
    if (read(sock, &bytes, sizeof(bytes)) != (ssize_t)sizeof(bytes) || bytes == 0) {
        std::fprintf(stderr, "CUDA_FULL_ERROR child read size failed\n");
        return 1;
    }
    CUmemGenericAllocationHandle imported = 0;
    CHECK_CU(cuMemImportFromShareableHandle(
        &imported,
        reinterpret_cast<void *>(static_cast<uintptr_t>(fd)),
        CU_MEM_HANDLE_TYPE_POSIX_FILE_DESCRIPTOR));
    close(fd);

    CUdeviceptr base = 0;
    CHECK_CU(cuMemAddressReserve(&base, bytes, bytes, 0, 0));
    CHECK_CU(cuMemMap(base, bytes, 0, imported, 0));
    CUmemAccessDesc access = {};
    access.location.type = CU_MEM_LOCATION_TYPE_DEVICE;
    access.location.id = 0;
    access.flags = CU_MEM_ACCESS_FLAGS_PROT_READWRITE;
    CHECK_CU(cuMemSetAccess(base, bytes, &access, 1));

    const size_t n = bytes / sizeof(uint32_t);
    std::vector<uint32_t> host(n);
    CHECK_CUDA(cudaMemcpy(host.data(), reinterpret_cast<void *>(base), bytes, cudaMemcpyDeviceToHost));
    for (size_t i = 0; i < n; i += 251) {
        uint32_t exp = (uint32_t)((i * 2654435761ull) ^ 0x1bc0de01u);
        if (host[i] != exp) {
            std::fprintf(stderr, "CUDA_FULL_ERROR ipc child read mismatch i=%zu got=%u exp=%u\n", i, host[i], exp);
            return 1;
        }
    }
    // Mutate the imported VRAM allocation directly on the GPU from Process B.
    axpy_u32<<<(n + 255) / 256, 256>>>(reinterpret_cast<uint32_t *>(base), reinterpret_cast<uint32_t *>(base), n, 3u, 19u);
    CHECK_CUDA(cudaDeviceSynchronize());

    CHECK_CU(cuMemUnmap(base, bytes));
    CHECK_CU(cuMemRelease(imported));
    CHECK_CU(cuMemAddressFree(base, bytes));
    CHECK_CUDA(cudaDeviceReset());

    char ok = 'K';
    if (write(sock, &ok, 1) != 1) return 1;
    close(sock);
    return 0;
}

static void test_ipc_cross_process(const char *self_exe) {
    step("ipc_cross_process");
    CUmemAllocationProp prop = {};
    prop.type = CU_MEM_ALLOCATION_TYPE_PINNED;
    prop.location.type = CU_MEM_LOCATION_TYPE_DEVICE;
    prop.location.id = 0;
    prop.requestedHandleTypes = CU_MEM_HANDLE_TYPE_POSIX_FILE_DESCRIPTOR;

    size_t gran = 0;
    CHECK_CU(cuMemGetAllocationGranularity(&gran, &prop, CU_MEM_ALLOC_GRANULARITY_MINIMUM));
    const size_t bytes = gran;
    CUmemGenericAllocationHandle handle = 0;
    CHECK_CU(cuMemCreate(&handle, bytes, &prop, 0));

    CUdeviceptr base = 0;
    CHECK_CU(cuMemAddressReserve(&base, bytes, gran, 0, 0));
    CHECK_CU(cuMemMap(base, bytes, 0, handle, 0));
    CUmemAccessDesc access = {};
    access.location.type = CU_MEM_LOCATION_TYPE_DEVICE;
    access.location.id = 0;
    access.flags = CU_MEM_ACCESS_FLAGS_PROT_READWRITE;
    CHECK_CU(cuMemSetAccess(base, bytes, &access, 1));

    const size_t n = bytes / sizeof(uint32_t);
    fill_pattern<<<(n + 255) / 256, 256>>>(reinterpret_cast<uint32_t *>(base), n, 0x1bc0de01u);
    CHECK_CUDA(cudaDeviceSynchronize());

    int export_fd = -1;
    CHECK_CU(cuMemExportToShareableHandle(&export_fd, handle, CU_MEM_HANDLE_TYPE_POSIX_FILE_DESCRIPTOR, 0));
    if (export_fd < 0) {
        std::fprintf(stderr, "CUDA_FULL_ERROR invalid exported posix fd=%d\n", export_fd);
        std::exit(1);
    }

    int sv[2] = {-1, -1};
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, sv) != 0) {
        std::fprintf(stderr, "CUDA_FULL_ERROR socketpair failed\n");
        std::exit(1);
    }
    pid_t pid = fork();
    if (pid < 0) {
        std::fprintf(stderr, "CUDA_FULL_ERROR fork failed\n");
        std::exit(1);
    }
    if (pid == 0) {
        close(sv[0]);
        close(export_fd);
        char fd_arg[32];
        std::snprintf(fd_arg, sizeof(fd_arg), "%d", sv[1]);
        char *const args[] = {const_cast<char *>(self_exe), const_cast<char *>("--ipc-child"), fd_arg, nullptr};
        execv(self_exe, args);
        _exit(127);
    }
    close(sv[1]);
    send_fd_over_unix(sv[0], export_fd);
    // Close parent's exported FD immediately to prove kernel retains backing across processes.
    close(export_fd);
    if (write(sv[0], &bytes, sizeof(bytes)) != (ssize_t)sizeof(bytes)) {
        std::fprintf(stderr, "CUDA_FULL_ERROR parent write size failed\n");
        std::exit(1);
    }
    char ack = 0;
    if (read(sv[0], &ack, 1) != 1 || ack != 'K') {
        std::fprintf(stderr, "CUDA_FULL_ERROR ipc child failed ack\n");
        std::exit(1);
    }
    close(sv[0]);
    int status = 0;
    if (waitpid(pid, &status, 0) != pid || !WIFEXITED(status) || WEXITSTATUS(status) != 0) {
        std::fprintf(stderr, "CUDA_FULL_ERROR ipc child exit status=%d\n", status);
        std::exit(1);
    }

    std::vector<uint32_t> host(n);
    CHECK_CUDA(cudaMemcpy(host.data(), reinterpret_cast<void *>(base), bytes, cudaMemcpyDeviceToHost));
    for (size_t i = 0; i < n; i += 251) {
        uint32_t orig = (uint32_t)((i * 2654435761ull) ^ 0x1bc0de01u);
        uint32_t exp = orig * 3u + 19u;
        if (host[i] != exp) {
            std::fprintf(stderr, "CUDA_FULL_ERROR ipc parent verify mismatch i=%zu got=%u exp=%u\n", i, host[i], exp);
            std::exit(1);
        }
    }
    std::printf("CUDA_FULL_IPC_VMM_FD status=PASS bytes=%zu\n", bytes);
    std::fflush(stdout);

    CHECK_CU(cuMemUnmap(base, bytes));
    CHECK_CU(cuMemRelease(handle));
    CHECK_CU(cuMemAddressFree(base, bytes));
}

static void test_managed_migration() {
    step("managed_migration");
    constexpr size_t bytes = 256 * 1024; // 64 x 4 KiB pages
    constexpr size_t n = bytes / sizeof(uint32_t);
    uint32_t *ptr = nullptr;
    CHECK_CUDA(cudaMallocManaged(&ptr, bytes));

    // 1. CPU touch (exercises CPU demand fault on managed VMA).
    for (size_t i = 0; i < n; ++i) {
        ptr[i] = (uint32_t)(i * 3u + 7u);
    }

    // 2. GPU read+write without explicit prefetch (exercises GPU replayable fault + RAM->VRAM CE migration).
    axpy_u32<<<(n + 255) / 256, 256>>>(ptr, ptr, n, 2u, 1u);
    CHECK_CUDA(cudaDeviceSynchronize());

    // 3. CPU verify (exercises CPU demand fault + VRAM->RAM CE migration).
    for (size_t i = 0; i < n; ++i) {
        uint32_t exp = (uint32_t)((i * 3u + 7u) * 2u + 1u);
        if (ptr[i] != exp) {
            std::fprintf(stderr, "CUDA_FULL_ERROR managed demand mismatch i=%zu got=%u exp=%u\n", i, ptr[i], exp);
            std::exit(1);
        }
    }

    // 4. Advise + explicit prefetch GPU -> mutate -> prefetch CPU -> verify.
    CUmemLocation gpu_loc{};
    gpu_loc.type = CU_MEM_LOCATION_TYPE_DEVICE;
    gpu_loc.id = 0;
    CUmemLocation cpu_loc{};
    cpu_loc.type = CU_MEM_LOCATION_TYPE_HOST;
    cpu_loc.id = 0;
    CHECK_CU(cuMemAdvise(reinterpret_cast<CUdeviceptr>(ptr), bytes, CU_MEM_ADVISE_SET_PREFERRED_LOCATION, gpu_loc));
    CHECK_CU(cuMemAdvise(reinterpret_cast<CUdeviceptr>(ptr), bytes, CU_MEM_ADVISE_SET_ACCESSED_BY, gpu_loc));
    CHECK_CU(cuMemPrefetchAsync(reinterpret_cast<CUdeviceptr>(ptr), bytes, gpu_loc, 0, nullptr));
    axpy_u32<<<(n + 255) / 256, 256>>>(ptr, ptr, n, 3u, 5u);
    CHECK_CU(cuMemPrefetchAsync(reinterpret_cast<CUdeviceptr>(ptr), bytes, cpu_loc, 0, nullptr));
    CHECK_CUDA(cudaDeviceSynchronize());

    for (size_t i = 0; i < n; ++i) {
        uint32_t mid = (uint32_t)((i * 3u + 7u) * 2u + 1u);
        uint32_t exp = mid * 3u + 5u;
        if (ptr[i] != exp) {
            std::fprintf(stderr, "CUDA_FULL_ERROR managed prefetch mismatch i=%zu got=%u exp=%u\n", i, ptr[i], exp);
            std::exit(1);
        }
    }

    CHECK_CUDA(cudaFree(ptr));
    std::printf("CUDA_FULL_MANAGED status=PASS bytes=%zu\n", bytes);
    std::fflush(stdout);
}

static void test_hmm_pageable() {
    step("hmm_pageable");
    int pageable = 0;
    CHECK_CUDA(cudaDeviceGetAttribute(&pageable, cudaDevAttrPageableMemoryAccess, 0));
    if (pageable != 1) {
        std::fprintf(stderr, "CUDA_FULL_ERROR pageableMemoryAccess=%d expected=1\n", pageable);
        std::exit(1);
    }

    constexpr size_t bytes = 64 * 1024; // 16 x 4 KiB anonymous pageable pages
    constexpr size_t n = bytes / sizeof(uint32_t);
    void *raw = mmap(nullptr, bytes, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (raw == MAP_FAILED) {
        std::fprintf(stderr, "CUDA_FULL_ERROR hmm mmap failed\n");
        std::exit(1);
    }
    auto *buf = static_cast<uint32_t *>(raw);
    for (size_t i = 0; i < n; ++i) {
        buf[i] = (uint32_t)((i * 11u) ^ 0x55aa0000u);
    }

    // Launch GPU kernel directly on unregistered anonymous Linux memory (HMM fault + mmu_interval_notifier).
    axpy_u32<<<(n + 255) / 256, 256>>>(buf, buf, n, 5u, 13u);
    CHECK_CUDA(cudaDeviceSynchronize());

    for (size_t i = 0; i < n; ++i) {
        uint32_t exp = (uint32_t)(((i * 11u) ^ 0x55aa0000u) * 5u + 13u);
        if (buf[i] != exp) {
            std::fprintf(stderr, "CUDA_FULL_ERROR hmm pageable mismatch i=%zu got=%u exp=%u\n", i, buf[i], exp);
            std::exit(1);
        }
    }

    // munmap triggers Linux mmu_interval_notifier invalidation callback.
    if (munmap(raw, bytes) != 0) {
        std::fprintf(stderr, "CUDA_FULL_ERROR hmm munmap failed\n");
        std::exit(1);
    }
    std::printf("CUDA_FULL_HMM_PAGEABLE status=PASS bytes=%zu pageable=%d\n", bytes, pageable);
    std::fflush(stdout);
}

__global__ void bad_deref_kernel(uint32_t *bad) {
    if (threadIdx.x == 0 && blockIdx.x == 0) {
        bad[0] = 0xdeadbeefU;
    }
}

static int run_fault_child() {
    uint32_t *dummy = nullptr;
    if (cudaMalloc(&dummy, 4096) != cudaSuccess) {
        return 2;
    }
    // Intentionally dereference an unmapped canonical VA so the GPU raises a
    // replayable MMU fault that Nova cancels via REPLAY_CANCEL_TARGETED.
    auto *unmapped = reinterpret_cast<uint32_t *>(static_cast<uintptr_t>(0x000012340000ULL));
    bad_deref_kernel<<<1, 32>>>(unmapped);
    cudaError_t err = cudaDeviceSynchronize();
    cudaFree(dummy);
    if (err == cudaSuccess) {
        std::fprintf(stderr, "CUDA_FULL_ERROR fault child unexpectedly succeeded\n");
        return 3;
    }
    std::printf("CUDA_FULL_FAULT_CHILD expected_err=%d (%s)\n", (int)err, cudaGetErrorString(err));
    std::fflush(stdout);
    return 0;
}

static void test_vram_oversubscription() {
    step("vram_oversub");
    size_t free_b = 0, total_b = 0;
    CHECK_CUDA(cudaMemGetInfo(&free_b, &total_b));
    // Fill remaining VRAM using descending chunk sizes so buddy fragmentation
    // cannot leave hundreds of MiB unallocated, leaving ~192 MiB free.
    std::vector<void *> holds;
    size_t held_bytes = 0;
    size_t target_hold = (free_b > (192ULL << 20)) ? (free_b - (192ULL << 20)) : 0;
    const size_t chunk_sizes[] = { 64ULL << 20, 32ULL << 20, 16ULL << 20, 8ULL << 20, 4ULL << 20 };
    for (size_t sz : chunk_sizes) {
        while (held_bytes + sz <= target_hold) {
            void *p = nullptr;
            if (cudaMalloc(&p, sz) != cudaSuccess) {
                cudaGetLastError();
                break;
            }
            holds.push_back(p);
            held_bytes += sz;
        }
    }
    size_t free_after = 0, total_after = 0;
    CHECK_CUDA(cudaMemGetInfo(&free_after, &total_after));
    // Allocate enough managed memory to exceed free VRAM and force automatic eviction.
    size_t managed_bytes = 512ULL << 20;
    if (free_after + (256ULL << 20) > managed_bytes) {
        managed_bytes = ((free_after + (256ULL << 20)) + ((64ULL << 20) - 1)) & ~((64ULL << 20) - 1);
    }
    if (managed_bytes > (3584ULL << 20)) {
        managed_bytes = 3584ULL << 20;
    }

    uint32_t *managed = nullptr;
    CHECK_CUDA(cudaMallocManaged(&managed, managed_bytes));
    size_t n = managed_bytes / sizeof(uint32_t);
    // Stride-initialize every 64 KiB chunk header & tail on CPU to verify eviction integrity.
    constexpr size_t chunk_u32 = 65536 / sizeof(uint32_t);
    size_t total_chunks = managed_bytes / 65536;
    for (size_t c = 0; c < total_chunks; ++c) {
        managed[c * chunk_u32] = (uint32_t)(c * 17u + 3u);
        managed[c * chunk_u32 + chunk_u32 - 1] = (uint32_t)(c * 31u + 9u);
    }
    // Launch GPU kernel over all managed chunks (> remaining free VRAM).
    axpy_u32<<<(n + 255) / 256, 256>>>(managed, managed, n, 2u, 1u);
    CHECK_CUDA(cudaDeviceSynchronize());

    // Release explicit holds and verify every single 64 KiB chunk header/tail on CPU!
    for (void *p : holds) {
        CHECK_CUDA(cudaFree(p));
    }
    for (size_t c = 0; c < total_chunks; ++c) {
        uint32_t exp0 = (uint32_t)((c * 17u + 3u) * 2u + 1u);
        uint32_t exp1 = (uint32_t)((c * 31u + 9u) * 2u + 1u);
        if (managed[c * chunk_u32] != exp0 || managed[c * chunk_u32 + chunk_u32 - 1] != exp1) {
            std::fprintf(stderr, "CUDA_FULL_ERROR oversub mismatch chunk=%zu got=(%u,%u) exp=(%u,%u)\n",
                         c, managed[c * chunk_u32], managed[c * chunk_u32 + chunk_u32 - 1], exp0, exp1);
            std::exit(1);
        }
    }
    CHECK_CUDA(cudaFree(managed));
    std::printf("CUDA_FULL_OVERSUB status=PASS held_mib=%zu free_after_mib=%zu managed_mib=%zu total_mib=%zu\n",
                held_bytes >> 20, free_after >> 20, managed_bytes >> 20, (held_bytes + managed_bytes) >> 20);
    std::fflush(stdout);
}

static void test_fault_isolation(const char *self) {
    step("fault_isolation");
    // Spawn a child process that triggers an illegal GPU memory fault while
    // this parent runs a healthy compute workload before, during, and after.
    pid_t pid = fork();
    if (pid < 0) {
        std::fprintf(stderr, "CUDA_FULL_ERROR fault fork failed\n");
        std::exit(1);
    }
    if (pid == 0) {
        execl(self, self, "--fault-child", nullptr);
        _exit(127);
    }

    constexpr size_t n = 1 << 18;
    std::vector<uint32_t> h_in(n), h_out(n, 0);
    for (size_t i = 0; i < n; ++i) {
        h_in[i] = (uint32_t)(i * 7u + 11u);
    }
    uint32_t *d_in = nullptr, *d_out = nullptr;
    CHECK_CUDA(cudaMalloc(&d_in, n * sizeof(uint32_t)));
    CHECK_CUDA(cudaMalloc(&d_out, n * sizeof(uint32_t)));
    CHECK_CUDA(cudaMemcpy(d_in, h_in.data(), n * sizeof(uint32_t), cudaMemcpyHostToDevice));
    for (int iter = 0; iter < 8; ++iter) {
        axpy_u32<<<(n + 255) / 256, 256>>>(d_in, d_out, n, 3u, (uint32_t)iter);
        CHECK_CUDA(cudaDeviceSynchronize());
    }
    CHECK_CUDA(cudaMemcpy(h_out.data(), d_out, n * sizeof(uint32_t), cudaMemcpyDeviceToHost));
    for (size_t i = 0; i < n; ++i) {
        uint32_t exp = (uint32_t)(h_in[i] * 3u + 7u);
        if (h_out[i] != exp) {
            std::fprintf(stderr, "CUDA_FULL_ERROR fault_iso parent mismatch i=%zu got=%u exp=%u\n",
                         i, h_out[i], exp);
            std::exit(1);
        }
    }
    CHECK_CUDA(cudaFree(d_in));
    CHECK_CUDA(cudaFree(d_out));

    int status = 0;
    if (waitpid(pid, &status, 0) < 0 || !WIFEXITED(status) || WEXITSTATUS(status) != 0) {
        std::fprintf(stderr, "CUDA_FULL_ERROR fault child bad status=0x%x\n", status);
        std::exit(1);
    }
    std::printf("CUDA_FULL_FAULT_ISOLATION status=PASS\n");
    std::fflush(stdout);
}

int main(int argc, char **argv) {
    if (argc >= 3 && std::strcmp(argv[1], "--ipc-child") == 0) {
        return run_ipc_child(std::atoi(argv[2]));
    }
    if (argc >= 2 && std::strcmp(argv[1], "--fault-child") == 0) {
        return run_fault_child();
    }
    if (argc >= 2 && std::strcmp(argv[1], "--oversub") == 0) {
        test_vram_oversubscription();
        CHECK_CUDA(cudaDeviceReset());
        return 0;
    }
    if (argc >= 2 && std::strcmp(argv[1], "--fault-iso") == 0) {
        test_fault_isolation(argv[0]);
        CHECK_CUDA(cudaDeviceReset());
        return 0;
    }
    test_device_info();
    test_large_vram_and_reuse();
    test_pinned_and_zerocopy();
    test_multistream_events();
    test_cublas_tensor_cores();
    test_cuda_graphs();
    test_multithread_churn();
    test_vmm_explicit();
    test_wmma_tensor_cores();
    test_ipc_cross_process(argv[0]);
    test_managed_migration();
    test_hmm_pageable();
    run_perf_diag();
    CHECK_CUDA(cudaDeviceReset());
    std::printf("CUDA_FULL_RESULT status=PASS tests=12\n");
    return 0;
}
