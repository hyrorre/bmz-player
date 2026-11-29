// Enabled only when building the worker for the Windows NVENC queue test.
#include <cwchar>

namespace nvenc_test {

enum class Fault { Eos, Fence, Lock, Device };
static Fault fault;
static ID3D12Device *render_device = nullptr;
static NV_ENCODE_API_FUNCTION_LIST driver;
static unsigned frames = 0;
static bool faulted = false;
static bool lock_rejected = false;
static NV_ENC_OUTPUT_PTR fault_output = nullptr;
static NV_ENC_INPUT_PTR fault_mapped_input = nullptr;
static NV_ENC_OUTPUT_PTR fault_mapped_output = nullptr;

static void trace(const char *message) {
    wchar_t path[MAX_PATH];
    const auto length = GetEnvironmentVariableW(L"BMZ_TEST_NVENC_TRACE", path, MAX_PATH);
    FILE *file = nullptr;
    if (length > 0 && length < MAX_PATH && _wfopen_s(&file, path, L"a") == 0) {
        std::fputs(message, file);
        std::fputc('\n', file);
        std::fclose(file);
    }
}

static NVENCSTATUS NVENCAPI encode(void *encoder, NV_ENC_PIC_PARAMS *picture) {
    if ((picture->encodePicFlags & NV_ENC_PIC_FLAG_EOS) != 0) {
        if (faulted && fault == Fault::Eos) {
            trace("EOS rejected");
            return NV_ENC_ERR_GENERIC;
        }
        if (faulted && fault == Fault::Fence) {
            trace("EOS accepted without advancing output fence");
            return NV_ENC_SUCCESS;
        }
        return driver.nvEncEncodePicture(encoder, picture);
    }
    if (++frames == 2) {
        faulted = true;
        fault_output = picture->outputBitstream;
        fault_mapped_input = static_cast<NV_ENC_INPUT_RESOURCE_D3D12 *>(picture->inputBuffer)->pInputBuffer;
        fault_mapped_output = static_cast<NV_ENC_OUTPUT_RESOURCE_D3D12 *>(picture->outputBitstream)->pOutputBuffer;
        wchar_t resume[MAX_PATH];
        const auto length = GetEnvironmentVariableW(L"BMZ_TEST_NVENC_RESUME", resume, MAX_PATH);
        if (length > 0 && length < MAX_PATH) {
            trace("awaiting input replacement");
            const auto deadline = GetTickCount64() + 10'000;
            while (GetFileAttributesW(resume) == INVALID_FILE_ATTRIBUTES && GetTickCount64() < deadline) {
                Sleep(20);
            }
        }
        if (fault == Fault::Device) {
            Microsoft::WRL::ComPtr<ID3D12Device5> removable;
            if (SUCCEEDED(render_device->QueryInterface(IID_PPV_ARGS(&removable)))) {
                removable->RemoveDevice();
                if (FAILED(render_device->GetDeviceRemovedReason())) {
                    trace("D3D12 device removed");
                }
            }
        }
        if (fault != Fault::Lock) {
            trace("frame accepted without advancing output fence");
            return NV_ENC_SUCCESS;
        }
    }
    return driver.nvEncEncodePicture(encoder, picture);
}

static NVENCSTATUS NVENCAPI lock(void *encoder, NV_ENC_LOCK_BITSTREAM *packet) {
    if (faulted && packet->outputBitstream == fault_output) {
        lock_rejected = true;
        trace("lock rejected");
        return NV_ENC_ERR_GENERIC;
    }
    return driver.nvEncLockBitstream(encoder, packet);
}

static NVENCSTATUS NVENCAPI unmap(void *encoder, NV_ENC_INPUT_PTR resource) {
    if (lock_rejected && (resource == fault_mapped_input || resource == fault_mapped_output)) {
        trace("unmap after failed lock");
    }
    return driver.nvEncUnmapInputResource(encoder, resource);
}

static DWORD WINAPI expire_test_worker(void *) {
    // Let a test run against a regressed worker without leaving a hung child behind.
    Sleep(30'000);
    ExitProcess(1);
}

static void install(NV_ENCODE_API_FUNCTION_LIST &api, ID3D12Device *device) {
    wchar_t mode[16];
    const auto length = GetEnvironmentVariableW(L"BMZ_TEST_NVENC_FAULT", mode, 16);
    if (length == 0 || length >= 16) {
        return;
    }
    if (std::wcscmp(mode, L"eos") == 0) {
        fault = Fault::Eos;
    } else if (std::wcscmp(mode, L"fence") == 0) {
        fault = Fault::Fence;
    } else if (std::wcscmp(mode, L"lock") == 0) {
        fault = Fault::Lock;
    } else if (std::wcscmp(mode, L"device") == 0) {
        fault = Fault::Device;
    } else {
        return;
    }
    if (auto thread = CreateThread(nullptr, 0, expire_test_worker, nullptr, 0, nullptr)) {
        CloseHandle(thread);
    }
    driver = api;
    render_device = device;
    api.nvEncEncodePicture = encode;
    api.nvEncLockBitstream = lock;
    api.nvEncUnmapInputResource = unmap;
}

} // namespace nvenc_test
