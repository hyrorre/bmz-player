#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <d3d12.h>
#include <wrl/client.h>
#include <array>
#include <cstdio>
#include <new>

#include "nvEncodeAPI.h"
#ifdef BMZ_NVENC_FAULT_TEST
#include "test_faults.h"
#endif

using Microsoft::WRL::ComPtr;

namespace {

using PacketWriter = void (*)(void *, const uint8_t *, uint32_t);
constexpr size_t slot_count = 3;

struct Slot {
    ComPtr<ID3D12CommandAllocator> allocator;
    ComPtr<ID3D12GraphicsCommandList> commands;
    ComPtr<ID3D12Resource> input;
    ComPtr<ID3D12Resource> output;
    ComPtr<ID3D12Fence> copied;
    ComPtr<ID3D12Fence> encoded;
    NV_ENC_REGISTERED_PTR registered_input = nullptr;
    NV_ENC_REGISTERED_PTR registered_output = nullptr;
    NV_ENC_INPUT_RESOURCE_D3D12 input_frame{};
    NV_ENC_OUTPUT_RESOURCE_D3D12 output_frame{};
    uint64_t sequence = 0;
    bool copy_signaled = true;
    bool pending = false;
    bool output_locked = false;
};

struct Session {
    HMODULE driver = nullptr;
    NV_ENCODE_API_FUNCTION_LIST api{};
    void *encoder = nullptr;
    ComPtr<ID3D12CommandQueue> queue;
    std::array<Slot, slot_count> slots;
    HANDLE fence_event = nullptr;
    uint64_t submitted = 0;
    uint32_t width = 0;
    uint32_t height = 0;
    bool initialized = false;

    bool start(ID3D12Device *device, ID3D12CommandQueue *render_queue,
               ID3D12Resource *source, unsigned codec, uint32_t fps_num, uint32_t fps_den,
               uint32_t bitrate, uint8_t quality, char *error, size_t capacity);
    bool open_slot(Slot &slot, ID3D12Device *device, D3D12_RESOURCE_DESC source_desc,
                   char *error, size_t capacity);
    bool submit(Slot &slot, ID3D12Resource *source, char *error, size_t capacity);
    bool read(Slot &slot, PacketWriter write, void *context, char *error, size_t capacity);
    bool release_picture(Slot &slot, char *error, size_t capacity);
    bool close(char *error, size_t capacity);
    bool wait_for_fence(ID3D12Fence *fence, uint64_t sequence, const char *operation,
                        char *error, size_t capacity) const;
    ~Session();

    bool nv(NVENCSTATUS status, const char *operation, char *error, size_t capacity) const {
        if (status == NV_ENC_SUCCESS) {
            return true;
        }
        const char *detail = encoder && api.nvEncGetLastErrorString
            ? api.nvEncGetLastErrorString(encoder) : nullptr;
        std::snprintf(error, capacity, "%s (NVENC %d)%s%s", operation, static_cast<int>(status),
                      detail && *detail ? ": " : "", detail ? detail : "");
        return false;
    }
};

bool dx(HRESULT status, const char *operation, char *error, size_t capacity) {
    if (SUCCEEDED(status)) {
        return true;
    }
    std::snprintf(error, capacity, "%s (HRESULT 0x%08lx)", operation, static_cast<unsigned long>(status));
    return false;
}

NV_ENC_FENCE_POINT_D3D12 fence_point(ID3D12Fence *fence, uint64_t value, bool signal) {
    NV_ENC_FENCE_POINT_D3D12 point{};
    point.version = NV_ENC_FENCE_POINT_D3D12_VER;
    point.pFence = fence;
    point.bWait = !signal;
    point.waitValue = signal ? 0 : value;
    point.bSignal = signal;
    point.signalValue = signal ? value : 0;
    return point;
}

bool Session::start(ID3D12Device *device, ID3D12CommandQueue *render_queue,
                    ID3D12Resource *source, unsigned codec, uint32_t fps_num, uint32_t fps_den,
                    uint32_t bitrate, uint8_t quality, char *error, size_t capacity) {
    const auto source_desc = source->GetDesc();
    if (source_desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM || codec > 1) {
        std::snprintf(error, capacity, "unsupported DX12 export texture or codec");
        return false;
    }
    width = static_cast<uint32_t>(source_desc.Width);
    height = source_desc.Height;
    queue = render_queue;

#if defined(_WIN64)
    driver = LoadLibraryExW(L"nvEncodeAPI64.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
#else
    driver = LoadLibraryExW(L"nvEncodeAPI.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
#endif
    if (!driver) {
        std::snprintf(error, capacity, "NVIDIA encoder DLL not available (%lu)", GetLastError());
        return false;
    }
    using CreateInstance = NVENCSTATUS (NVENCAPI *)(NV_ENCODE_API_FUNCTION_LIST *);
    auto create_instance = reinterpret_cast<CreateInstance>(GetProcAddress(driver, "NvEncodeAPICreateInstance"));
    if (!create_instance) {
        std::snprintf(error, capacity, "NVIDIA encoder DLL does not expose NvEncodeAPICreateInstance");
        return false;
    }
    api.version = NV_ENCODE_API_FUNCTION_LIST_VER;
    if (!nv(create_instance(&api), "create NVENC API", error, capacity)) {
        return false;
    }
#ifdef BMZ_NVENC_FAULT_TEST
    nvenc_test::install(api, device);
#endif

    NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS open{};
    open.version = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER;
    open.apiVersion = NVENCAPI_VERSION;
    open.device = device;
    open.deviceType = NV_ENC_DEVICE_TYPE_DIRECTX;
    if (!nv(api.nvEncOpenEncodeSessionEx(&open, &encoder), "open DX12 encoder", error, capacity)) {
        return false;
    }

    const GUID codecs[] = {NV_ENC_CODEC_H264_GUID, NV_ENC_CODEC_HEVC_GUID};
    const GUID profiles[] = {NV_ENC_H264_PROFILE_HIGH_GUID, NV_ENC_HEVC_PROFILE_MAIN_GUID};
    NV_ENC_PRESET_CONFIG preset{};
    preset.version = NV_ENC_PRESET_CONFIG_VER;
    preset.presetCfg.version = NV_ENC_CONFIG_VER;
    if (!nv(api.nvEncGetEncodePresetConfigEx(encoder, codecs[codec], NV_ENC_PRESET_P4_GUID,
                                           NV_ENC_TUNING_INFO_HIGH_QUALITY, &preset),
            "query NVENC P4 preset", error, capacity)) {
        return false;
    }
    auto &config = preset.presetCfg;
    config.profileGUID = profiles[codec];
    config.gopLength = 250;
    // Keep the same encoding order and latency as the FFmpeg fallback.
    config.frameIntervalP = 1;
    config.rcParams.enableLookahead = 0;
    config.rcParams.multiPass = NV_ENC_MULTI_PASS_DISABLED;
    config.rcParams.rateControlMode = NV_ENC_PARAMS_RC_VBR;
    config.rcParams.averageBitRate = bitrate;
    config.rcParams.maxBitRate = bitrate;
    config.rcParams.vbvBufferSize = bitrate * 2;
    config.rcParams.targetQuality = bitrate == 0 ? quality : 0;
    config.rcParams.targetQualityLSB = 0;
    if (codec == 0) {
        auto &h264 = config.encodeCodecConfig.h264Config;
        h264.chromaFormatIDC = 1;
        h264.disableSPSPPS = 0;
        h264.repeatSPSPPS = 1;
        h264.idrPeriod = config.gopLength;
    } else {
        auto &hevc = config.encodeCodecConfig.hevcConfig;
        hevc.chromaFormatIDC = 1;
        hevc.inputBitDepth = NV_ENC_BIT_DEPTH_8;
        hevc.outputBitDepth = NV_ENC_BIT_DEPTH_8;
        hevc.disableSPSPPS = 0;
        hevc.repeatSPSPPS = 1;
        hevc.idrPeriod = config.gopLength;
    }

    NV_ENC_INITIALIZE_PARAMS init{};
    init.version = NV_ENC_INITIALIZE_PARAMS_VER;
    init.encodeGUID = codecs[codec];
    init.presetGUID = NV_ENC_PRESET_P4_GUID;
    init.tuningInfo = NV_ENC_TUNING_INFO_HIGH_QUALITY;
    init.encodeWidth = init.darWidth = width;
    init.encodeHeight = init.darHeight = height;
    init.maxEncodeWidth = width;
    init.maxEncodeHeight = height;
    init.frameRateNum = fps_num;
    init.frameRateDen = fps_den;
    init.enablePTD = 1;
    init.bufferFormat = NV_ENC_BUFFER_FORMAT_ARGB;
    init.encodeConfig = &config;
    if (!nv(api.nvEncInitializeEncoder(encoder, &init), "initialize DX12 encoder", error, capacity)) {
        return false;
    }
    initialized = true;

    fence_event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    if (!fence_event) {
        std::snprintf(error, capacity, "create DX12 fence event (%lu)", GetLastError());
        return false;
    }
    for (auto &slot : slots) {
        if (!open_slot(slot, device, source_desc, error, capacity)) {
            return false;
        }
    }
    return true;
}

bool Session::open_slot(Slot &slot, ID3D12Device *device, D3D12_RESOURCE_DESC source_desc,
                        char *error, size_t capacity) {
    auto input_desc = source_desc;
    input_desc.Flags = D3D12_RESOURCE_FLAG_NONE;
    D3D12_HEAP_PROPERTIES default_heap{};
    default_heap.Type = D3D12_HEAP_TYPE_DEFAULT;
    default_heap.CreationNodeMask = default_heap.VisibleNodeMask = 1;
    D3D12_HEAP_PROPERTIES readback_heap = default_heap;
    readback_heap.Type = D3D12_HEAP_TYPE_READBACK;
    D3D12_RESOURCE_DESC output_desc{};
    output_desc.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
    output_desc.Width = 4ull * width * height + 1024 * 1024;
    output_desc.Height = output_desc.DepthOrArraySize = output_desc.MipLevels = 1;
    output_desc.SampleDesc.Count = 1;
    output_desc.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
    if (!dx(device->CreateCommittedResource(&default_heap, D3D12_HEAP_FLAG_NONE, &input_desc,
                                            D3D12_RESOURCE_STATE_COMMON, nullptr, IID_PPV_ARGS(&slot.input)),
            "allocate NVENC input texture", error, capacity) ||
        !dx(device->CreateCommittedResource(&readback_heap, D3D12_HEAP_FLAG_NONE, &output_desc,
                                            D3D12_RESOURCE_STATE_COPY_DEST, nullptr, IID_PPV_ARGS(&slot.output)),
            "allocate compressed output buffer", error, capacity) ||
        !dx(device->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT, IID_PPV_ARGS(&slot.allocator)),
            "create DX12 copy allocator", error, capacity) ||
        !dx(device->CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, slot.allocator.Get(), nullptr,
                                     IID_PPV_ARGS(&slot.commands)), "create DX12 copy list", error, capacity) ||
        !dx(slot.commands->Close(), "close initial DX12 copy list", error, capacity) ||
        !dx(device->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&slot.copied)),
            "create DX12 input fence", error, capacity) ||
        !dx(device->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&slot.encoded)),
            "create DX12 output fence", error, capacity)) {
        return false;
    }

    NV_ENC_REGISTER_RESOURCE resource{};
    resource.version = NV_ENC_REGISTER_RESOURCE_VER;
    resource.resourceType = NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX;
    resource.width = width;
    resource.height = height;
    resource.resourceToRegister = slot.input.Get();
    resource.bufferFormat = NV_ENC_BUFFER_FORMAT_ARGB;
    resource.bufferUsage = NV_ENC_INPUT_IMAGE;
    auto registration_fence = fence_point(slot.copied.Get(), 0, false);
    resource.pInputFencePoint = &registration_fence;
    if (!nv(api.nvEncRegisterResource(encoder, &resource), "register DX12 input", error, capacity)) {
        return false;
    }
    slot.registered_input = resource.registeredResource;
    resource = {};
    resource.version = NV_ENC_REGISTER_RESOURCE_VER;
    resource.resourceType = NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX;
    resource.width = static_cast<uint32_t>(output_desc.Width);
    resource.height = 1;
    resource.resourceToRegister = slot.output.Get();
    resource.bufferFormat = NV_ENC_BUFFER_FORMAT_U8;
    resource.bufferUsage = NV_ENC_OUTPUT_BITSTREAM;
    if (!nv(api.nvEncRegisterResource(encoder, &resource), "register DX12 output", error, capacity)) {
        return false;
    }
    slot.registered_output = resource.registeredResource;
    return true;
}

bool Session::submit(Slot &slot, ID3D12Resource *source, char *error, size_t capacity) {
    auto &commands = slot.commands;
    auto &input_frame = slot.input_frame;
    auto &output_frame = slot.output_frame;
    if (!dx(slot.allocator->Reset(), "reset DX12 copy allocator", error, capacity) ||
        !dx(commands->Reset(slot.allocator.Get(), nullptr), "reset DX12 copy list", error, capacity)) {
        return false;
    }
    D3D12_RESOURCE_BARRIER barrier{};
    barrier.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
    barrier.Transition.pResource = slot.input.Get();
    barrier.Transition.Subresource = D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;
    barrier.Transition.StateBefore = D3D12_RESOURCE_STATE_COMMON;
    barrier.Transition.StateAfter = D3D12_RESOURCE_STATE_COPY_DEST;
    commands->ResourceBarrier(1, &barrier);
    commands->CopyResource(slot.input.Get(), source);
    barrier.Transition.StateBefore = D3D12_RESOURCE_STATE_COPY_DEST;
    barrier.Transition.StateAfter = D3D12_RESOURCE_STATE_COMMON;
    commands->ResourceBarrier(1, &barrier);
    if (!dx(commands->Close(), "close DX12 copy list", error, capacity)) {
        return false;
    }

    NV_ENC_MAP_INPUT_RESOURCE mapped{};
    mapped.version = NV_ENC_MAP_INPUT_RESOURCE_VER;
    mapped.registeredResource = slot.registered_input;
    if (!nv(api.nvEncMapInputResource(encoder, &mapped), "map NVENC input", error, capacity)) {
        return false;
    }
    input_frame.pInputBuffer = mapped.mappedResource;
    mapped = {};
    mapped.version = NV_ENC_MAP_INPUT_RESOURCE_VER;
    mapped.registeredResource = slot.registered_output;
    if (!nv(api.nvEncMapInputResource(encoder, &mapped), "map NVENC output", error, capacity)) {
        return false;
    }
    output_frame.pOutputBuffer = mapped.mappedResource;

    ID3D12CommandList *lists[] = {commands.Get()};
    queue->ExecuteCommandLists(1, lists);
    const auto sequence = submitted + 1;
    slot.copy_signaled = dx(queue->Signal(slot.copied.Get(), sequence), "signal DX12 copy", error, capacity);
    if (!slot.copy_signaled) {
        return false;
    }
    slot.sequence = submitted = sequence;
    input_frame.version = NV_ENC_INPUT_RESOURCE_D3D12_VER;
    input_frame.inputFencePoint = fence_point(slot.copied.Get(), sequence, false);
    output_frame.version = NV_ENC_OUTPUT_RESOURCE_D3D12_VER;
    output_frame.outputFencePoint = fence_point(slot.encoded.Get(), sequence, true);

    NV_ENC_PIC_PARAMS picture{};
    picture.version = NV_ENC_PIC_PARAMS_VER;
    picture.pictureStruct = NV_ENC_PIC_STRUCT_FRAME;
    picture.inputBuffer = &input_frame;
    picture.outputBitstream = &output_frame;
    picture.bufferFmt = NV_ENC_BUFFER_FORMAT_ARGB;
    picture.inputWidth = width;
    picture.inputHeight = height;
    picture.frameIdx = static_cast<uint32_t>(sequence - 1);
    picture.inputTimeStamp = sequence - 1;
    picture.inputDuration = 1;
    const auto status = api.nvEncEncodePicture(encoder, &picture);
    slot.pending = status == NV_ENC_SUCCESS || status == NV_ENC_ERR_NEED_MORE_INPUT;
    return nv(status, "submit DX12 frame", error, capacity);
}

bool Session::read(Slot &slot, PacketWriter write, void *context, char *error, size_t capacity) {
    if (!wait_for_fence(slot.encoded.Get(), slot.sequence, "wait for NVENC output", error, capacity)) {
        return false;
    }
    NV_ENC_LOCK_BITSTREAM packet{};
    packet.version = NV_ENC_LOCK_BITSTREAM_VER;
    packet.outputBitstream = &slot.output_frame;
    if (!nv(api.nvEncLockBitstream(encoder, &packet), "read compressed NVENC frame", error, capacity)) {
        return false;
    }
    slot.output_locked = true;
    slot.pending = false;
    if (write && packet.bitstreamSizeInBytes != 0 && packet.bitstreamBufferPtr) {
        write(context, static_cast<const uint8_t *>(packet.bitstreamBufferPtr), packet.bitstreamSizeInBytes);
    }
    return release_picture(slot, error, capacity);
}

bool Session::release_picture(Slot &slot, char *error, size_t capacity) {
    auto &input_frame = slot.input_frame;
    auto &output_frame = slot.output_frame;
    if (slot.output_locked) {
        if (!nv(api.nvEncUnlockBitstream(encoder, &output_frame), "unlock NVENC output", error, capacity)) {
            return false;
        }
        slot.output_locked = false;
    }
    if (input_frame.pInputBuffer) {
        if (!nv(api.nvEncUnmapInputResource(encoder, input_frame.pInputBuffer), "unmap NVENC input", error, capacity)) {
            return false;
        }
        input_frame.pInputBuffer = nullptr;
    }
    if (output_frame.pOutputBuffer) {
        if (!nv(api.nvEncUnmapInputResource(encoder, output_frame.pOutputBuffer), "unmap NVENC output", error, capacity)) {
            return false;
        }
        output_frame.pOutputBuffer = nullptr;
    }
    return true;
}

bool Session::wait_for_fence(ID3D12Fence *fence, uint64_t sequence, const char *operation,
                             char *error, size_t capacity) const {
    auto completed = fence->GetCompletedValue();
    if (completed < sequence) {
        if (!dx(fence->SetEventOnCompletion(sequence, fence_event), operation, error, capacity)) {
            return false;
        }
        const auto status = WaitForSingleObject(fence_event, 1000);
        if (status != WAIT_OBJECT_0) {
            std::snprintf(error, capacity, "%s (wait status %lu)", operation, status);
            return false;
        }
        completed = fence->GetCompletedValue();
    }
    if (completed == UINT64_MAX || completed < sequence) {
        std::snprintf(error, capacity, "%s (fence did not complete)", operation);
        return false;
    }
    return true;
}

bool Session::close(char *error, size_t capacity) {
    if (!encoder) {
        return true;
    }
    for (const auto &slot : slots) {
        if (!slot.copy_signaled) {
            std::snprintf(error, capacity, "cannot verify completion of the DX12 copy");
            return false;
        }
        if (slot.sequence &&
            !wait_for_fence(slot.copied.Get(), slot.sequence, "wait for DX12 copy", error, capacity)) {
            return false;
        }
    }
    if (initialized) {
        NV_ENC_PIC_PARAMS eos{};
        eos.version = NV_ENC_PIC_PARAMS_VER;
        eos.encodePicFlags = NV_ENC_PIC_FLAG_EOS;
        if (!nv(api.nvEncEncodePicture(encoder, &eos), "finish DX12 encoder", error, capacity)) {
            return false;
        }
    }
    for (size_t offset = 0; offset < slots.size(); ++offset) {
        auto &slot = slots[(submitted + offset) % slots.size()];
        // A pending submission may only be unmapped after a successful bitstream lock.
        if (slot.pending ? !read(slot, nullptr, nullptr, error, capacity)
                         : !release_picture(slot, error, capacity)) {
            return false;
        }
        if (slot.registered_input &&
            !nv(api.nvEncUnregisterResource(encoder, slot.registered_input), "unregister NVENC input", error, capacity)) {
            return false;
        }
        if (slot.registered_output &&
            !nv(api.nvEncUnregisterResource(encoder, slot.registered_output), "unregister NVENC output", error, capacity)) {
            return false;
        }
    }
    return nv(api.nvEncDestroyEncoder(encoder), "destroy DX12 encoder", error, capacity);
}

Session::~Session() {
    if (fence_event) {
        CloseHandle(fence_event);
    }
    if (driver) {
        FreeLibrary(driver);
    }
}

} // namespace

extern "C" {

void *bmz_nvenc_open(void *device, void *queue, void *texture, unsigned codec,
                     uint32_t fps_num, uint32_t fps_den, uint32_t bitrate, uint8_t quality,
                     char *error, size_t capacity) {
    auto *session = new (std::nothrow) Session;
    if (!session) {
        std::snprintf(error, capacity, "allocate DX12 encoder session");
        return nullptr;
    }
    if (!session->start(static_cast<ID3D12Device *>(device), static_cast<ID3D12CommandQueue *>(queue),
                        static_cast<ID3D12Resource *>(texture), codec, fps_num, fps_den, bitrate, quality,
                        error, capacity)) {
        char ignored[1];
        if (session->close(ignored, sizeof(ignored))) {
            delete session;
        }
        return nullptr;
    }
    return session;
}

size_t bmz_nvenc_slots() {
    return slot_count;
}

int bmz_nvenc_submit(void *session, size_t index, void *texture, char *error, size_t capacity) {
    auto *s = static_cast<Session *>(session);
    return s->submit(s->slots[index], static_cast<ID3D12Resource *>(texture), error, capacity);
}

int bmz_nvenc_read(void *session, size_t index, PacketWriter write, void *context, char *error, size_t capacity) {
    auto *s = static_cast<Session *>(session);
    return s->read(s->slots[index], write, context, error, capacity);
}

int bmz_nvenc_close(void *session, char *error, size_t capacity) {
    auto *s = static_cast<Session *>(session);
    if (!s->close(error, capacity)) {
        // The export runs in its own process. Keep driver-owned resources alive until it exits.
        return 0;
    }
    delete s;
    return 1;
}

} // extern "C"
