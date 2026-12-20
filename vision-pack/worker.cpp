// Private, length-bounded Windows x64 pipe worker. No CLI filenames or model search.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include "onnxruntime_c_api.h"
#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstring>
#include <cstdint>
#include <string>
#include <vector>

namespace {
using Clock = std::chrono::steady_clock;
constexpr size_t pixels = 3 * 224 * 224;
constexpr size_t features = 384;
constexpr uint32_t magic = 0x3156544d; // MTV1
constexpr unsigned max_batch = 4;
static_assert(sizeof(float) == 4 && sizeof(void*) == 8);

const OrtApi* ort;
[[noreturn]] void fail(unsigned code) {
    // No exception or model-specific error text is sent over stdout.
    ExitProcess(code);
}
void check(OrtStatus* status) {
    if (status) {
        ort->ReleaseStatus(status);
        fail(4);
    }
}
bool receive(void* data, size_t bytes, bool eof_ok = false) {
    auto p = static_cast<uint8_t*>(data);
    while (bytes) {
        DWORD n = 0;
        if (!ReadFile(GetStdHandle(STD_INPUT_HANDLE), p, static_cast<DWORD>(bytes), &n, nullptr)) {
            if (eof_ok && GetLastError() == ERROR_BROKEN_PIPE) return false;
            fail(2);
        }
        if (!n) {
            if (eof_ok) return false;
            fail(2);
        }
        p += n;
        bytes -= n;
        eof_ok = false;
    }
    return true;
}
void send(const void* data, size_t bytes) {
    auto p = static_cast<const uint8_t*>(data);
    while (bytes) {
        DWORD n = 0;
        if (!WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), p, static_cast<DWORD>(bytes), &n, nullptr) || !n)
            fail(2);
        p += n;
        bytes -= n;
    }
}

struct Encoder {
    OrtSession* session = nullptr;
    OrtMemoryInfo* memory = nullptr;
    OrtEnv* env = nullptr;

    Encoder(bool gpu) {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX);
        constexpr DWORD dirs = LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
        if (!SetDefaultDllDirectories(dirs)) fail(3);
        std::wstring dir(32768, L'\0');
        auto n = GetModuleFileNameW(nullptr, dir.data(), static_cast<DWORD>(dir.size()));
        if (!n || n >= dir.size()) fail(3);
        dir.resize(n);
        dir.erase(dir.rfind(L'\\') + 1);
        auto lib = LoadLibraryExW((dir + L"onnxruntime.dll").c_str(), nullptr, dirs);
        if (!lib) fail(3);
        using GetAPI = decltype(&OrtGetApiBase);
        GetAPI get_api = reinterpret_cast<GetAPI>(GetProcAddress(lib, "OrtGetApiBase"));
        if (!get_api || std::strcmp(get_api()->GetVersionString(), "1.23.2") != 0) fail(3);
        ort = get_api()->GetApi(ORT_API_VERSION);
        if (!ort) fail(3);
        check(ort->CreateEnv(ORT_LOGGING_LEVEL_ERROR, "muffin", &env));
        check(ort->DisableTelemetryEvents(env));
        OrtSessionOptions* options = nullptr;
        check(ort->CreateSessionOptions(&options));
        check(ort->SetIntraOpNumThreads(options, 2));
        check(ort->SetInterOpNumThreads(options, 1));
        check(ort->SetSessionGraphOptimizationLevel(options, ORT_ENABLE_EXTENDED));
        check(ort->AddSessionConfigEntry(options, "session.intra_op.allow_spinning", "0"));
        if (gpu) {
            OrtCUDAProviderOptionsV2* cuda = nullptr;
            check(ort->CreateCUDAProviderOptions(&cuda));
            const char* keys[] = {"device_id", "gpu_mem_limit", "arena_extend_strategy",
                                  "cudnn_conv_algo_search", "use_tf32"};
            const char* values[] = {"0", "1073741824", "kSameAsRequested", "HEURISTIC", "0"};
            check(ort->UpdateCUDAProviderOptions(cuda, keys, values, 5));
            check(ort->SessionOptionsAppendExecutionProvider_CUDA_V2(options, cuda));
            ort->ReleaseCUDAProviderOptions(cuda);
        }
        check(ort->CreateSession(env, (dir + L"model.onnx").c_str(), options, &session));
        ort->ReleaseSessionOptions(options);
        size_t inputs = 0, outputs = 0;
        check(ort->SessionGetInputCount(session, &inputs));
        check(ort->SessionGetOutputCount(session, &outputs));
        if (inputs != 1 || outputs != 1) fail(5);
        check(ort->CreateCpuMemoryInfo(OrtArenaAllocator, OrtMemTypeDefault, &memory));
    }
    ~Encoder() {
        ort->ReleaseMemoryInfo(memory);
        ort->ReleaseSession(session);
        ort->ReleaseEnv(env);
    }

    void infer(uint32_t count, float* input, float* output) {
        if (!std::all_of(input, input + pixels * count, [](float x) {
            return std::isfinite(x) && x >= -3.0f && x <= 3.0f;
        })) fail(5);
        const int64_t shape[] = {count, 3, 224, 224};
        OrtValue* tensor = nullptr;
        check(ort->CreateTensorWithDataAsOrtValue(memory, input, pixels * count * sizeof(float),
             shape, 4, ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT, &tensor));
        const char* in_name = "pixel_values";
        const char* out_name = "cls";
        const OrtValue* in = tensor;
        OrtValue* result = nullptr;
        check(ort->Run(session, nullptr, &in_name, &in, 1, &out_name, 1, &result));
        ort->ReleaseValue(tensor);
        OrtTensorTypeAndShapeInfo* dims = nullptr;
        check(ort->GetTensorTypeAndShape(result, &dims));
        ONNXTensorElementDataType type;
        size_t rank = 0;
        check(ort->GetTensorElementType(dims, &type));
        check(ort->GetDimensionsCount(dims, &rank));
        if (rank != 2 || type != ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT) fail(5);
        int64_t sizes[2];
        check(ort->GetDimensions(dims, sizes, 2));
        if (sizes[0] != count || sizes[1] != features) fail(5);
        ort->ReleaseTensorTypeAndShapeInfo(dims);
        void* data = nullptr;
        check(ort->GetTensorMutableData(result, &data));
        const float* row = static_cast<const float*>(data);
        for (unsigned i = 0; i < count; ++i, row += features, output += features) {
            double norm = 0.0;
            for (size_t j = 0; j < features; ++j) norm += static_cast<double>(row[j]) * row[j];
            if (!std::isfinite(norm) || norm < 1e-16) fail(5);
            const double scale = 1.0 / std::sqrt(norm);
            for (size_t j = 0; j < features; ++j) output[j] = static_cast<float>(row[j] * scale);
        }
        ort->ReleaseValue(result);
    }
};
} // namespace

int main(int argc, char** argv) {
    if (argc != 2) return 2;
    const bool gpu = !std::strcmp(argv[1], "cuda");
    if (!gpu && std::strcmp(argv[1], "cpu")) return 2;
    Encoder encoder(gpu);
    std::vector<float> input(pixels * max_batch);
    std::array<float, features * max_batch> output{};
    std::array<uint32_t, max_batch> indices{};
    send(gpu ? "MTV1GPU" : "MTV1CPU", 8);
    uint32_t marker;
    while (receive(&marker, sizeof(marker), true)) {
        if (marker != magic) return 2;
        uint64_t batch;
        uint32_t count;
        receive(&batch, sizeof(batch));
        receive(&count, sizeof(count));
        if (!count || count > max_batch) return 2;
        for (unsigned i = 0; i < count; ++i) {
            receive(&indices[i], sizeof(indices[i]));
            for (unsigned p = 0; p < i; ++p) if (indices[p] == indices[i]) return 2;
            receive(input.data() + pixels * i, pixels * sizeof(float));
        }
        const auto start = Clock::now();
        encoder.infer(count, input.data(), output.data());
        uint64_t us = std::chrono::duration_cast<std::chrono::microseconds>(Clock::now() - start).count();
        send(&marker, sizeof(marker));
        send(&batch, sizeof(batch));
        send(&count, sizeof(count));
        send(&us, sizeof(us));
        for (unsigned i = 0; i < count; ++i) {
            send(&indices[i], sizeof(indices[i]));
            send(output.data() + features * i, features * sizeof(float));
        }
    }
    return 0;
}
