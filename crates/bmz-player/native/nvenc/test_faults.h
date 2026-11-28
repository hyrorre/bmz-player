// Enabled only when building the worker for the Windows NVENC queue test.
#include <cwchar>

namespace nvenc_test {

enum class Fault { Eos, Fence, Lock };
static Fault fault;
static NV_ENCODE_API_FUNCTION_LIST driver;
static unsigned frames = 0;
static bool faulted = false;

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
        if (fault != Fault::Lock) {
            trace("frame accepted without advancing output fence");
            return NV_ENC_SUCCESS;
        }
    }
    return driver.nvEncEncodePicture(encoder, picture);
}

static NVENCSTATUS NVENCAPI lock(void *encoder, NV_ENC_LOCK_BITSTREAM *packet) {
    if (faulted) {
        trace("lock rejected");
        return NV_ENC_ERR_GENERIC;
    }
    return driver.nvEncLockBitstream(encoder, packet);
}

static NVENCSTATUS NVENCAPI unmap(void *encoder, NV_ENC_INPUT_PTR resource) {
    if (faulted) {
        trace("unmap after failed lock");
    }
    return driver.nvEncUnmapInputResource(encoder, resource);
}

static DWORD WINAPI expire_test_worker(void *) {
    // Let a test run against a regressed worker without leaving a hung child behind.
    Sleep(30'000);
    ExitProcess(1);
}

static void install(NV_ENCODE_API_FUNCTION_LIST &api) {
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
    } else {
        return;
    }
    if (auto thread = CreateThread(nullptr, 0, expire_test_worker, nullptr, 0, nullptr)) {
        CloseHandle(thread);
    }
    driver = api;
    api.nvEncEncodePicture = encode;
    api.nvEncLockBitstream = lock;
    api.nvEncUnmapInputResource = unmap;
}

} // namespace nvenc_test
