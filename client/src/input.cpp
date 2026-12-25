#include "input.h"
#include "addon_host.h"
#include "input_policy.h"
#include "native_plugin_host.h"
#include "render_boundary.h"
#include "xhbar_runtime.h"

#include <MinHook.h>
#include <dbt.h>
#include <imgui.h>
#include <imgui_impl_win32.h>
#include <xinput.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <cwchar>
#include <fstream>
#include <optional>
#include <string_view>

extern IMGUI_IMPL_API LRESULT ImGui_ImplWin32_WndProcHandler(
    HWND window, UINT message, WPARAM wParam, LPARAM lParam);

namespace
{

using XInputGetStateFunction         = DWORD(WINAPI*)(DWORD, XINPUT_STATE*);
using PadUpdateFunction              = void(__thiscall*)(void*);
using PadRefreshFunction             = void(__thiscall*)(void*);
using RetailKeyboardCallbackFunction = LRESULT(CALLBACK*)(
    HWND, UINT, WPARAM, LPARAM, UINT_PTR, DWORD_PTR);

constexpr unsigned int                  kDisconnectedControllerPollFrames = 120;
constexpr ULONGLONG                     kControllerPollIntervalMs         = 250;
constexpr ULONGLONG                     kControllerRefreshIntervalMs      = 1000;
constexpr std::size_t                   kMaxPadRecords                    = 64;
constexpr std::array<unsigned char, 24> kStandardPadMap{
    34, 35, 32, 33, 38, 39, 36, 37, 42, 43, 40, 41, 9, 7, 6, 8, 4, 45, 2, 5, 47, 3, 0, 1
};
// Retail 1.23b PadDevice layout and update RVA: xivl-client-structs@25c9d48,
// manifests/input_stack_routing.json and manifests/structs.json.
constexpr std::uintptr_t kPadRefreshRva             = 0x00933630;
constexpr std::uintptr_t kPadUpdateRva              = 0x009337a0;
constexpr std::uintptr_t kRetailKeyboardCallbackRva = 0x009317e0;
constexpr std::size_t    kPadRecordVectorOffset     = 0x1c;
constexpr std::size_t    kPadStateOffset            = 0x28;
constexpr std::size_t    kPadRecordSize             = 0x72c;
constexpr std::size_t    kDirectInputDeviceOffset   = 0x724;
constexpr std::size_t    kXInputSlotOffset          = 0x28;
constexpr std::size_t    kPadEnabledOffset          = 0x1ce;
constexpr std::size_t    kPadMapOffset              = 0xac;
constexpr std::size_t    kSelectedPadRecordOffset   = 0x1c8;
constexpr std::size_t    kPadRefreshCounterOffset   = 0x1cc;
constexpr std::size_t    kDirectInputControllerSlot = kXInputControllerCount;
// Wine 11.18's XInput interface, also used by its controller update thread.
constexpr GUID kWineXInputInterface{ 0x6c53d5fd, 0x6480, 0x440f, { 0xb6, 0x18, 0x47, 0x67, 0x50, 0xc5, 0xe1, 0xa6 } };

WNDPROC                        gOriginalWindowProcedure        = nullptr;
XInputGetStateFunction         gXInputGetState                 = nullptr;
PadUpdateFunction              gOriginalPadUpdate              = nullptr;
RetailKeyboardCallbackFunction gOriginalRetailKeyboardCallback = nullptr;
BahamutRuntimeTelemetry*       gTelemetry                      = nullptr;

struct ControllerHotSwap
{
    PadRefreshFunction                                     refresh = nullptr;
    ControllerActivitySelection                            selection;
    std::array<ControllerActivity, kXInputControllerCount> controllers{};
    ULONGLONG                                              nextPoll    = 0;
    ULONGLONG                                              nextRefresh = 0;
    std::uint32_t                                          deviceMask  = 0;
    std::uint32_t                                          boundRecord = 0;
    int                                                    active      = -1;
    bool                                                   managed     = false;
};

ControllerHotSwap                                 gHotSwap;
std::atomic<bool>                                 gControllerDevicesChanged{ false };
ControllerSelection                               gControllerSelection;
ClientPadMailbox                                  gDirectInputMailbox;
InputReleasePolicy                                gInputReleasePolicy;
std::array<std::uint32_t, kXInputControllerCount> gControllerPacketNumbers{};
std::array<bool, kXInputControllerCount>          gControllerConnected{};
unsigned int                                      gControllerPollFrame          = kDisconnectedControllerPollFrames - 1;
volatile LONG                                     gOverlayVisible               = 0;
NativePluginHost*                                 gNativePluginHost             = nullptr;
AddonHost*                                        gAddonHost                    = nullptr;
HWND                                              gInputWindow                  = nullptr;
HDEVNOTIFY                                        gControllerDeviceNotification = nullptr;
volatile LONG                                     gInputWindowActive            = 0;
std::atomic<bool>                                 gMenuMouse{ false };
std::atomic<bool>                                 gMenuKeyboard{ false };
UINT                                              gActivationMessage     = 0;
bool                                              gFillModeHotkeyEnabled = false;
bool                                              gFpsHotkeyEnabled      = false;

void RecordTestResult(std::string_view text);

bool IsExecutableProtection(DWORD protection)
{
    const DWORD base = protection & 0xff;
    return base == PAGE_EXECUTE || base == PAGE_EXECUTE_READ || base == PAGE_EXECUTE_READWRITE || base == PAGE_EXECUTE_WRITECOPY;
}

bool IsModuleCodeAddress(void* address, HMODULE expectedModule)
{
    MEMORY_BASIC_INFORMATION memory{};
    if (VirtualQuery(address, &memory, sizeof(memory)) == 0 || memory.State != MEM_COMMIT || !IsExecutableProtection(memory.Protect))
    {
        return false;
    }
    HMODULE owner = nullptr;
    if (!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                            reinterpret_cast<LPCWSTR>(address),
                            &owner))
    {
        return false;
    }
    return owner == expectedModule;
}

void* ResolvePadTarget(const char* testExport, std::uintptr_t rva)
{
    HMODULE host = GetModuleHandleW(nullptr);
    if (host == nullptr)
    {
        return nullptr;
    }
    wchar_t     path[MAX_PATH]{};
    const DWORD length = GetModuleFileNameW(host, path, ARRAYSIZE(path));
    if (length == 0 || length >= ARRAYSIZE(path))
    {
        return nullptr;
    }
    const wchar_t* name = wcsrchr(path, L'\\');
    name                = name == nullptr ? path : name + 1;
    if (_wcsicmp(name, L"bahamut-test-client.exe") == 0)
    {
        return reinterpret_cast<void*>(GetProcAddress(host, testExport));
    }
    return reinterpret_cast<unsigned char*>(host) + rva;
}

bool EnvironmentFlagEnabled(const wchar_t* name)
{
    wchar_t     value[8]{};
    const DWORD count = GetEnvironmentVariableW(name, value, ARRAYSIZE(value));
    return count != 0 && count < ARRAYSIZE(value) && value[0] != L'0';
}

void RecordTestResult(std::string_view text)
{
    wchar_t     path[32768]{};
    const DWORD count = GetEnvironmentVariableW(L"BAHAMUT_TEST_INPUT_RESULT_FILE",
                                                path,
                                                ARRAYSIZE(path));
    if (count == 0 || count >= ARRAYSIZE(path))
    {
        return;
    }
    std::ofstream file(path, std::ios::trunc);
    if (file)
    {
        file << text;
    }
}

void SetOverlayVisible(bool visible)
{
    const LONG previous = InterlockedExchange(&gOverlayVisible, visible ? 1 : 0);
    if (previous != (visible ? 1 : 0) && gTelemetry != nullptr)
    {
        InterlockedIncrement(&gTelemetry->overlayToggleCount);
    }
}

unsigned char* SelectedPadRecord(void* device)
{
    const auto bytes = static_cast<unsigned char*>(device);
    const auto begin = *reinterpret_cast<unsigned char**>(
        bytes + kPadRecordVectorOffset);
    const auto end = *reinterpret_cast<unsigned char**>(
        bytes + kPadRecordVectorOffset + sizeof(void*));
    const std::uint32_t selected = *reinterpret_cast<std::uint32_t*>(
        bytes + kSelectedPadRecordOffset);
    const std::uintptr_t beginAddress = reinterpret_cast<std::uintptr_t>(begin);
    const std::uintptr_t endAddress   = reinterpret_cast<std::uintptr_t>(end);
    if (begin == nullptr || endAddress < beginAddress || selected == 0)
    {
        return nullptr;
    }
    const std::size_t count = (endAddress - beginAddress) / kPadRecordSize;
    if (selected > count)
    {
        return nullptr;
    }
    return begin + (selected - 1) * kPadRecordSize;
}

std::uint32_t ControllerActivityBits(const XINPUT_GAMEPAD& pad)
{
    std::uint32_t bits = pad.wButtons;
    if (pad.bLeftTrigger > 100)
        bits |= 1u << 16;
    if (pad.bRightTrigger > 100)
        bits |= 1u << 17;
    const std::array<SHORT, 4> axes{ pad.sThumbLX, pad.sThumbLY, pad.sThumbRX, pad.sThumbRY };
    for (std::size_t index = 0; index < axes.size(); ++index)
    {
        if (axes[index] < -18000)
            bits |= 1u << (18 + index * 2);
        if (axes[index] > 18000)
            bits |= 1u << (19 + index * 2);
    }
    return bits;
}

std::uint32_t BindXInputRecord(void* device, int slot)
{
    auto*      bytes = static_cast<unsigned char*>(device);
    auto*      begin = *reinterpret_cast<unsigned char**>(bytes + kPadRecordVectorOffset);
    auto*      end   = *reinterpret_cast<unsigned char**>(bytes + kPadRecordVectorOffset + sizeof(void*));
    const auto first = reinterpret_cast<std::uintptr_t>(begin);
    const auto last  = reinterpret_cast<std::uintptr_t>(end);
    if (slot < 0 || begin == nullptr || last < first || (last - first) % kPadRecordSize != 0)
        return 0;
    const auto count = (last - first) / kPadRecordSize;
    if (count > kMaxPadRecords)
        return 0;
    for (std::size_t index = 0; index < count; ++index)
    {
        auto* record = begin + index * kPadRecordSize;
        if (record[1] == 0)
            continue;
        // Retail stores an increasing enumeration serial here; polling and
        // vibration require the live Wine XInput slot instead.
        auto& assigned = *reinterpret_cast<DWORD*>(record + kXInputSlotOffset);
        if (assigned != static_cast<DWORD>(slot))
        {
            char message[160]{};
            std::snprintf(message, sizeof(message), "Bahamut controller: retail record %u slot %lu rebound to Wine XInput slot %d\n", static_cast<unsigned int>(index + 1), assigned, slot);
            OutputDebugStringA(message);
            assigned = static_cast<DWORD>(slot);
        }
        return static_cast<std::uint32_t>(index + 1);
    }
    return 0;
}

std::uint32_t PollControllers(ULONGLONG now, bool devicesChanged)
{
    const bool scanDisconnected = devicesChanged || now >= gHotSwap.nextPoll;
    if (scanDisconnected)
        gHotSwap.nextPoll = now + kControllerPollIntervalMs;
    std::uint32_t mask = 0;
    for (DWORD index = 0; index < kXInputControllerCount; ++index)
    {
        auto& controller = gHotSwap.controllers[index];
        if (controller.connected || scanDisconnected)
        {
            XINPUT_STATE state{};
            controller.connected = gXInputGetState(index, &state) == ERROR_SUCCESS;
            controller.controls  = controller.connected ? ControllerActivityBits(state.Gamepad) : 0;
        }
        if (controller.connected)
            mask |= 1u << index;
    }
    return mask;
}

void RefreshPadRecords(void* device)
{
    // Retail owns the records; enumeration must preserve the current input state.
    auto*      state    = reinterpret_cast<ClientPadState*>(static_cast<unsigned char*>(device) + kPadStateOffset);
    const auto previous = *state;
    gHotSwap.refresh(device);
    *state = previous;
}

void EnsurePadBindings(unsigned char* map)
{
    // Preserve custom layouts, including partially assigned maps.
    if (std::all_of(map, map + kStandardPadMap.size(), [](unsigned char value)
                    {
                        return value == 0xff;
                    }))
    {
        std::copy(kStandardPadMap.begin(), kStandardPadMap.end(), map);
    }
}

bool PrepareControllerHotSwap(void* device)
{
    if (gHotSwap.refresh == nullptr || device == nullptr)
        return false;
    const bool          topologyChanged = gControllerDevicesChanged.exchange(false, std::memory_order_acq_rel);
    const ULONGLONG     now             = GetTickCount64();
    const std::uint32_t mask            = PollControllers(now, topologyChanged);
    const int           active          = gHotSwap.selection.Update(gHotSwap.controllers);
    const bool          changed         = active != gHotSwap.active;
    gHotSwap.active                     = active;
    gHotSwap.managed                    = gHotSwap.managed || active >= 0;
    const bool devicesChanged           = topologyChanged || mask != gHotSwap.deviceMask;
    gHotSwap.deviceMask                 = mask;
    if (!gHotSwap.managed)
        return false; // Leave an explicitly configured DirectInput device alone.

    std::uint32_t record = BindXInputRecord(device, active);
    if (devicesChanged || (active >= 0 && record == 0 && now >= gHotSwap.nextRefresh))
    {
        // Wine may expose XInput before DirectInput; retry missing records once a second.
        RefreshPadRecords(device);
        gHotSwap.nextRefresh = now + kControllerRefreshIntervalMs;
        record               = BindXInputRecord(device, active);
    }
    auto* bytes                                                         = static_cast<unsigned char*>(device);
    *reinterpret_cast<std::uint32_t*>(bytes + kSelectedPadRecordOffset) = record;
    // Suppress retail's 150-frame retry, which would rebuild the records after binding.
    *reinterpret_cast<std::uint16_t*>(bytes + kPadRefreshCounterOffset) = 0;
    if (devicesChanged || changed || record != gHotSwap.boundRecord)
    {
        char message[192]{};
        std::snprintf(message, sizeof(message), "Bahamut controller: connected=0x%x active=%d record=%u device-change=%u\n", mask, active, record, topologyChanged ? 1u : 0u);
        OutputDebugStringA(message);
    }
    gHotSwap.boundRecord = record;
    // The retail update otherwise stays disabled after starting without a pad.
    bytes[kPadEnabledOffset] = 1;
    EnsurePadBindings(bytes + kPadMapOffset);
    return changed || topologyChanged || record == 0;
}

void __fastcall HookedPadUpdate(void* device, void*)
{
    const auto previousHeld = device == nullptr ? 0 : reinterpret_cast<ClientPadState*>(static_cast<unsigned char*>(device) + kPadStateOffset)->stateDwords[4];
    const bool release      = PrepareControllerHotSwap(device);
    gOriginalPadUpdate(device);
    if (release)
        ReleaseClientPad(*reinterpret_cast<ClientPadState*>(
                             static_cast<unsigned char*>(device) + kPadStateOffset),
                         previousHeld);
    unsigned char* record = device == nullptr ? nullptr : SelectedPadRecord(device);
    if (record == nullptr)
    {
        gDirectInputMailbox.Publish({}, false);
        bahamut_client::xhbar::OnPadUpdate(nullptr, false, false);
        return;
    }

    auto* state = reinterpret_cast<ClientPadState*>(
        static_cast<unsigned char*>(device) + kPadStateOffset);
    // Backend 1 (XInput) uses the same state words as DirectInput.
    const bool directInput = record[1] == 0 && *reinterpret_cast<void**>(record + kDirectInputDeviceOffset) != nullptr;
    if (directInput)
    {
        gDirectInputMailbox.Publish(*state, true);
    }
    else
    {
        gDirectInputMailbox.Publish({}, false);
    }
    bahamut_client::xhbar::OnPadUpdate(state, true, InterlockedCompareExchange(&gInputWindowActive, 0, 0) != 0);
}

bool IsKeyboardMessage(UINT message)
{
    return message == WM_CHAR || message == WM_KEYDOWN || message == WM_KEYUP || message == WM_SYSKEYDOWN || message == WM_SYSKEYUP;
}

bool IsVirtualKeyMessage(UINT message)
{
    return message == WM_KEYDOWN || message == WM_KEYUP || message == WM_SYSKEYDOWN || message == WM_SYSKEYUP;
}

InputMessageKind KeyMessageKind(UINT message)
{
    if (message == WM_KEYUP || message == WM_SYSKEYUP)
    {
        return InputMessageKind::VirtualKeyUp;
    }
    if (message == WM_CHAR)
    {
        return InputMessageKind::Character;
    }
    return InputMessageKind::VirtualKeyDown;
}

bool IsMouseMessage(UINT message)
{
    return message >= WM_MOUSEFIRST && message <= WM_MOUSELAST;
}

bool IsKeyDown(UINT message)
{
    return message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
}

bool IsKeyUp(UINT message)
{
    return message == WM_KEYUP || message == WM_SYSKEYUP;
}

void* ResolveRetailKeyboardCallbackTarget()
{
    HMODULE host = GetModuleHandleW(nullptr);
    if (host == nullptr)
    {
        return nullptr;
    }
    wchar_t     path[MAX_PATH]{};
    const DWORD length = GetModuleFileNameW(host, path, ARRAYSIZE(path));
    if (length == 0 || length >= ARRAYSIZE(path))
    {
        return nullptr;
    }
    const wchar_t* name = wcsrchr(path, L'\\');
    name                = name == nullptr ? path : name + 1;
    if (_wcsicmp(name, L"bahamut-test-client.exe") == 0)
    {
        auto* entry = reinterpret_cast<unsigned char*>(
            GetProcAddress(host, "_BahamutTestKeyboardCallback@24"));
        if (entry == nullptr)
        {
            // The llvm-mingw stub exports the stdcall callback undecorated.
            entry = reinterpret_cast<unsigned char*>(
                GetProcAddress(host, "BahamutTestKeyboardCallback"));
        }
        if (entry != nullptr && entry[0] == 0xe9)
        {
            const auto displacement = *reinterpret_cast<std::int32_t*>(entry + 1);
            return entry + 5 + displacement;
        }
        return entry;
    }
    return reinterpret_cast<unsigned char*>(host) + kRetailKeyboardCallbackRva;
}

bool IsShiftKey(WPARAM key)
{
    return key == VK_SHIFT || key == VK_LSHIFT || key == VK_RSHIFT;
}

bool IsConfiguredBuiltInKey(WPARAM key)
{
    return (key == VK_F11 && gFillModeHotkeyEnabled) || (key == VK_F12 && gFpsHotkeyEnabled);
}

bool HandleBuiltInKey(HWND window, UINT message, WPARAM key, LPARAM lParam)
{
    if (window != gInputWindow || !IsVirtualKeyMessage(message) || !IsConfiguredBuiltInKey(key) || InterlockedCompareExchange(&gInputWindowActive, 0, 0) == 0)
    {
        return false;
    }
    if (IsKeyDown(message) && (lParam & (1LL << 30)) == 0)
    {
        if (key == VK_F11)
        {
            SetWireframeEnabled(!IsWireframeEnabled());
        }
        else
        {
            if (gAddonHost != nullptr)
            {
                gAddonHost->DispatchCommand("/fps");
            }
        }
    }
    if (IsKeyDown(message))
    {
        gInputReleasePolicy.CaptureKey(static_cast<std::size_t>(key));
    }
    else
    {
        gInputReleasePolicy.RouteKey(
            static_cast<std::size_t>(key), InputMessageKind::VirtualKeyUp);
    }
    if (gTelemetry != nullptr)
    {
        InterlockedIncrement(&gTelemetry->inputCaptureCount);
    }
    return true;
}

LRESULT CALLBACK HookedRetailKeyboardCallback(HWND window, UINT message, WPARAM wParam, LPARAM lParam, UINT_PTR subclassId, DWORD_PTR referenceData)
{
    if (HandleBuiltInKey(window, message, wParam, lParam))
    {
        return 0;
    }
    return gOriginalRetailKeyboardCallback(window, message, wParam, lParam, subclassId, referenceData);
}

bool IsMouseButtonDown(UINT message)
{
    return message == WM_LBUTTONDOWN || message == WM_LBUTTONDBLCLK || message == WM_RBUTTONDOWN || message == WM_RBUTTONDBLCLK || message == WM_MBUTTONDOWN || message == WM_MBUTTONDBLCLK || message == WM_XBUTTONDOWN || message == WM_XBUTTONDBLCLK;
}

bool IsMouseButtonUp(UINT message)
{
    return message == WM_LBUTTONUP || message == WM_RBUTTONUP || message == WM_MBUTTONUP || message == WM_XBUTTONUP;
}

std::optional<std::size_t> MouseButton(UINT message, WPARAM wParam)
{
    switch (message)
    {
        case WM_LBUTTONDOWN:
        case WM_LBUTTONDBLCLK:
        case WM_LBUTTONUP:
            return 0;
        case WM_RBUTTONDOWN:
        case WM_RBUTTONDBLCLK:
        case WM_RBUTTONUP:
            return 1;
        case WM_MBUTTONDOWN:
        case WM_MBUTTONDBLCLK:
        case WM_MBUTTONUP:
            return 2;
        case WM_XBUTTONDOWN:
        case WM_XBUTTONDBLCLK:
        case WM_XBUTTONUP:
            return GET_XBUTTON_WPARAM(wParam) == XBUTTON1 ? 3 : 4;
        default:
            return std::nullopt;
    }
}

void ClearInputReleaseLocks(HWND window)
{
    const InputLockSnapshot snapshot = gInputReleasePolicy.Clear();
    if (ImGui::GetCurrentContext() == nullptr)
    {
        return;
    }
    for (std::size_t key = 0; key < snapshot.capturedKeys.size(); ++key)
    {
        if (snapshot.capturedKeys[key])
        {
            ImGui_ImplWin32_WndProcHandler(
                window, WM_KEYUP, static_cast<WPARAM>(key), 0);
        }
    }
    constexpr UINT mouseMessages[] = {
        WM_LBUTTONUP, WM_RBUTTONUP, WM_MBUTTONUP, WM_XBUTTONUP, WM_XBUTTONUP
    };
    for (std::size_t button = 0; button < snapshot.capturedMouse.size(); ++button)
    {
        if (!snapshot.capturedMouse[button])
        {
            continue;
        }
        const WPARAM wParam = button < 3
                                  ? 0
                                  : MAKEWPARAM(0, button == 3 ? XBUTTON1 : XBUTTON2);
        ImGui_ImplWin32_WndProcHandler(window, mouseMessages[button], wParam, 0);
    }
}

LRESULT CALLBACK OverlayWindowProcedure(HWND window, UINT message, WPARAM wParam, LPARAM lParam)
{
    if (window == gInputWindow && message == WM_DEVICECHANGE && (wParam == DBT_DEVNODES_CHANGED || wParam == DBT_DEVICEARRIVAL || wParam == DBT_DEVICEREMOVECOMPLETE))
    {
        // The old and replacement controllers can occupy the same XInput
        // slot between polls. Queue the refresh for the game's input thread;
        // never mutate retail-owned device records from a window callback.
        gControllerDevicesChanged.store(true, std::memory_order_release);
    }
    if (window == gInputWindow && message == WM_NCDESTROY && gControllerDeviceNotification != nullptr)
    {
        UnregisterDeviceNotification(gControllerDeviceNotification);
        gControllerDeviceNotification = nullptr;
    }
    if (window == gInputWindow && message == gActivationMessage && message != 0)
    {
        bool consumed = false;
        gNativePluginHost->OnWindowMessage(
            window, WM_ACTIVATE, InterlockedCompareExchange(&gInputWindowActive, 0, 0) != 0 ? WA_ACTIVE : WA_INACTIVE, 0, consumed);
        return 0;
    }
    if (window == gInputWindow && message == WM_ACTIVATE)
    {
        const bool active = LOWORD(wParam) != WA_INACTIVE;
        InterlockedExchange(&gInputWindowActive, active ? 1 : 0);
    }
    const bool                       keyboard    = IsKeyboardMessage(message);
    const bool                       virtualKey  = IsVirtualKeyMessage(message);
    const bool                       mouse       = IsMouseMessage(message);
    const std::size_t                key         = virtualKey && wParam < 256
                                                       ? static_cast<std::size_t>(wParam)
                                                       : 0;
    const std::optional<std::size_t> mouseButton = MouseButton(message, wParam);

    if (message == WM_KILLFOCUS || message == WM_CANCELMODE)
    {
        ClearInputReleaseLocks(window);
    }
    bool consumed = false;
    gNativePluginHost->OnWindowMessage(
        window, message, wParam, lParam, consumed);
    if (consumed)
    {
        if (gTelemetry != nullptr)
        {
            InterlockedIncrement(&gTelemetry->inputCaptureCount);
        }
        return 0;
    }
    const bool              activeGameWindow = window == gInputWindow && InterlockedCompareExchange(&gInputWindowActive, 0, 0) != 0;
    const InputReleaseRoute keyRoute         = virtualKey && wParam < 256
                                                   ? gInputReleasePolicy.RouteKey(key, KeyMessageKind(message))
                                                   : InputReleaseRoute::None;
    if (keyRoute == InputReleaseRoute::ImGui)
    {
        if (IsKeyUp(message) && ImGui::GetCurrentContext() != nullptr)
        {
            ImGui_ImplWin32_WndProcHandler(window, message, wParam, lParam);
        }
        if (gTelemetry != nullptr)
        {
            InterlockedIncrement(&gTelemetry->inputCaptureCount);
        }
        return 0;
    }
    if (keyRoute == InputReleaseRoute::Forward)
    {
        if (IsShiftKey(wParam) && ImGui::GetCurrentContext() != nullptr)
        {
            ImGui_ImplWin32_WndProcHandler(window, message, wParam, lParam);
        }
        if (gTelemetry != nullptr)
        {
            InterlockedIncrement(&gTelemetry->inputForwardCount);
        }
        return CallWindowProcW(gOriginalWindowProcedure, window, message, wParam, lParam);
    }

    const InputReleaseRoute mouseRoute = mouseButton
                                             ? gInputReleasePolicy.RouteMouse(*mouseButton,
                                                                              IsMouseButtonUp(message)
                                                                                  ? MouseMessageKind::ButtonUp
                                                                                  : MouseMessageKind::ButtonDown)
                                             : InputReleaseRoute::None;
    if (mouseRoute == InputReleaseRoute::ImGui)
    {
        if (ImGui::GetCurrentContext() != nullptr)
        {
            ImGui_ImplWin32_WndProcHandler(window, message, wParam, lParam);
        }
        if (gTelemetry != nullptr)
        {
            InterlockedIncrement(&gTelemetry->inputCaptureCount);
        }
        return 0;
    }
    if (mouseRoute == InputReleaseRoute::Forward)
    {
        if (IsMouseButtonUp(message) && ImGui::GetCurrentContext() != nullptr)
        {
            ImGui_ImplWin32_WndProcHandler(window, message, wParam, lParam);
        }
        if (gTelemetry != nullptr)
        {
            InterlockedIncrement(&gTelemetry->inputForwardCount);
        }
        return CallWindowProcW(gOriginalWindowProcedure, window, message, wParam, lParam);
    }

    if (HandleBuiltInKey(window, message, wParam, lParam))
    {
        return 0;
    }
    if (virtualKey && IsConfiguredBuiltInKey(wParam) && IsKeyDown(message) && !activeGameWindow)
    {
        gInputReleasePolicy.ForwardKey(key);
        if (gTelemetry != nullptr)
        {
            InterlockedIncrement(&gTelemetry->inputForwardCount);
        }
        return CallWindowProcW(gOriginalWindowProcedure,
                               window,
                               message,
                               wParam,
                               lParam);
    }

    if (ImGui::GetCurrentContext() != nullptr)
    {
        const bool shiftMessage   = virtualKey && IsShiftKey(wParam);
        const bool shiftDragInput = mouse && (ImGui::GetIO().KeyShift || (GetKeyState(VK_SHIFT) & 0x8000) != 0);
        // HUD windows need Shift; a menu window takes clicks over it and typing
        // in its text fields without it. Pointer moves still reach the game.
        const bool pointerMove  = message == WM_MOUSEMOVE;
        const bool menuMouse    = mouse && !pointerMove && gMenuMouse.load(std::memory_order_acquire);
        const bool menuKeyboard = keyboard && gMenuKeyboard.load(std::memory_order_acquire);
        if ((pointerMove && !shiftDragInput) || message == WM_MOUSELEAVE)
        {
            // Keeps ImGui's pointer current so menu hover works without Shift.
            ImGui_ImplWin32_WndProcHandler(window, message, wParam, lParam);
        }
        if (shiftMessage || shiftDragInput || menuMouse || menuKeyboard)
        {
            ImGui_ImplWin32_WndProcHandler(window, message, wParam, lParam);
            const ImGuiIO& io          = ImGui::GetIO();
            const bool     interactive = io.KeyShift || menuMouse || menuKeyboard;
            // A menu text dialog owns the whole keyboard while it is open, so no
            // key reaches the game's chat or movement in between ImGui frames.
            const bool capture = menuKeyboard || (interactive && ((keyboard && (io.WantCaptureKeyboard || io.WantTextInput)) || (mouse && io.WantCaptureMouse)));
            if (capture)
            {
                if (virtualKey && IsKeyDown(message) && wParam < 256)
                {
                    gInputReleasePolicy.CaptureKey(key);
                }
                if (mouseButton && IsMouseButtonDown(message))
                {
                    gInputReleasePolicy.CaptureMouse(*mouseButton);
                }
                if (gTelemetry != nullptr)
                {
                    InterlockedIncrement(&gTelemetry->inputCaptureCount);
                }
                return 0;
            }
        }
    }

    if (virtualKey && IsKeyDown(message) && wParam < 256)
    {
        gInputReleasePolicy.ForwardKey(key);
    }
    if (mouseButton && IsMouseButtonDown(message))
    {
        gInputReleasePolicy.ForwardMouse(*mouseButton);
    }
    if ((keyboard || mouse) && gTelemetry != nullptr)
    {
        InterlockedIncrement(&gTelemetry->inputForwardCount);
    }
    return CallWindowProcW(gOriginalWindowProcedure, window, message, wParam, lParam);
}

// FUN_00CC6D00: sleeps the input loop for the rest of 1/rate seconds; rate is 30.
constexpr std::uintptr_t              kInputPacingRva       = 0x008C6D00;
constexpr std::array<std::uint8_t, 8> kInputPacingSignature = { 0x83, 0xEC, 0x08, 0x53, 0x56, 0x57, 0x8B, 0xF1 };
// FUN_00D42940 (pads and mouse) and FUN_00D429B0 (keyboard): held-button repeat.
constexpr std::uintptr_t              kButtonRepeatRva       = 0x00942940;
constexpr std::array<std::uint8_t, 9> kButtonRepeatSignature = { 0x55, 0x56, 0x8B, 0xD1, 0x57, 0x0F, 0xBF, 0x7A, 0x04 };
constexpr std::uintptr_t              kKeyRepeatRva          = 0x009429B0;
constexpr std::array<std::uint8_t, 6> kKeyRepeatSignature    = { 0x33, 0xC0, 0x66, 0x39, 0x41, 0x04 };
constexpr std::size_t                 kRepeatThresholdOffset = 0x0C;
constexpr std::size_t                 kRepeatRestartOffset   = 0x0D;
// FUN_00547ED0: publishes a mouse poll unless it equals the previous one.
constexpr std::uintptr_t              kMousePublishRva       = 0x00147ED0;
constexpr std::array<std::uint8_t, 7> kMousePublishSignature = { 0x6A, 0xFF, 0x68, 0x03, 0xAA, 0xE6, 0x00 };
constexpr std::size_t                 kPreviousMouseOffset   = 0x28;
constexpr std::size_t                 kMouseButtonsIndex     = 3;
constexpr std::uint32_t               kRightMouseButton      = 4;
constexpr std::uint32_t               kLeftAndRightButtons   = 5;
// The interface elements under the pointer and behind all the windows, whose input part is at 0xB4.
constexpr std::uintptr_t kPointedElement     = 0x01357028;
constexpr std::uintptr_t kDesktopElement     = 0x013597F8;
constexpr std::size_t    kElementInputOffset = 0xB4;
// FUN_00547570: turns the held keys of a binding into a direction, from -100 to 100. Forward is -100.
constexpr std::uintptr_t               kMoveKeysRva          = 0x00147570;
constexpr std::array<std::uint8_t, 12> kMoveKeysSignature    = { 0x51, 0x53, 0x55, 0x8B, 0x6C, 0x24, 0x10, 0x56, 0x8B, 0x74, 0x24, 0x18 };
constexpr std::uintptr_t               kMoveCommand          = 0x013390D8;
constexpr std::size_t                  kBindingCommandOffset = 0x18;
constexpr std::size_t                  kBindingForwardOffset = 0x78;
// FUN_00617A80: builds the view. The blend time falls from 30 to 0 in one second.
constexpr std::uintptr_t               kCameraViewRva       = 0x00217A80;
constexpr std::array<std::uint8_t, 12> kCameraViewSignature = { 0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x81, 0xEC, 0x64, 0x01, 0x00, 0x00 };
constexpr std::size_t                  kCameraEyeOffset     = 0x310;
constexpr std::size_t                  kCameraFocusOffset   = 0x320;
constexpr std::size_t                  kCameraModeOffset    = 0x434; // 1, 3, 5, and 7 are first person.
constexpr std::size_t                  kCameraBlendOffset   = 0x43C;
constexpr float                        kCameraBlendTime     = 30.0F;
constexpr float                        kCameraDragEaseMs    = 35.0F;
// FUN_00675C30: runs before a frame that redraws the map. It moves the labels but
// leaves the picture, flagged in bit 0, to a 50 ms timer that calls FUN_006762F0.
constexpr std::uintptr_t               kMapArrangeRva       = 0x00275C30;
constexpr std::array<std::uint8_t, 9>  kMapArrangeSignature = { 0x83, 0xEC, 0x10, 0x56, 0x57, 0x8B, 0x7C, 0x24, 0x20 };
constexpr std::uintptr_t               kMapPictureRva       = 0x002762F0;
constexpr std::array<std::uint8_t, 12> kMapPictureSignature = { 0x83, 0xEC, 0x20, 0x57, 0x8B, 0xF9, 0x80, 0xBF, 0x00, 0x06, 0x00, 0x00 };
constexpr std::size_t                  kMapPendingOffset    = 0xA68;
// FUN_00679940: that timer's callback. Scrolling uses elapsed time, but the zoom
// animation counts calls and is negative when idle.
constexpr std::uintptr_t               kMapTickRva            = 0x00279940;
constexpr std::array<std::uint8_t, 12> kMapTickSignature      = { 0x83, 0xEC, 0x18, 0x56, 0x8B, 0xF1, 0xE8, 0x85, 0xE7, 0xFF, 0xFF, 0xF6 };
constexpr std::size_t                  kMapZoomStepOffset     = 0x604;
constexpr std::size_t                  kMapScrollSpeedOffset  = 0x674;
constexpr std::size_t                  kMapTickIntervalOffset = 0x9B0;
constexpr std::uint32_t                kMapTickIntervalMs     = 50;
// FUN_00A61130: reads the collision body's position, which replaces the ground
// position its controller asked for. Down steep slopes the body lags more than 1 above it.
constexpr std::uintptr_t               kBodyPositionRva       = 0x00661130;
constexpr std::array<std::uint8_t, 12> kBodyPositionSignature = { 0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x8B, 0x49, 0x2C, 0x83, 0xEC, 0x10 };
constexpr std::uintptr_t               kCharacterBodyVtable   = 0x00FEE210;
constexpr std::size_t                  kBodyControllerOffset  = 0x48;
constexpr std::size_t                  kBodyLastHeightOffset  = 0x74;
constexpr std::size_t                  kAskedPositionOffset   = 0x10;
constexpr float                        kMaxBodyLift           = 1.5F; // More is a drop, not a slope.
// FUN_00660D80: picks the player's next ground height from the current one.
constexpr std::uintptr_t               kGroundStepRva       = 0x00260D80;
constexpr std::array<std::uint8_t, 12> kGroundStepSignature = { 0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x81, 0xEC, 0x94, 0x00, 0x00, 0x00 };
constexpr std::size_t                  kActorNodeOffset     = 0x0C;
// FUN_00AC9770: moves the physics objects a character wears, such as a bag.
constexpr std::uintptr_t               kMoveWornRva       = 0x006C9770;
constexpr std::array<std::uint8_t, 10> kMoveWornSignature = { 0x55, 0x8B, 0xE9, 0x8B, 0x45, 0x08, 0x85, 0xC0, 0x56, 0x57 };
// FUN_00AC9880: moves the cloth of a character once its animation is ready.
constexpr std::uintptr_t               kPoseStepRva       = 0x006C9880;
constexpr std::array<std::uint8_t, 11> kPoseStepSignature = { 0x8B, 0x44, 0x24, 0x08, 0x85, 0xC0, 0x57, 0x8B, 0xF9, 0x76, 0x2F };
constexpr std::size_t                  kWornPoseOffset    = 0x38;
// FUN_00AEEC00: bends a hip and a knee so that the foot reaches a point.
constexpr std::uintptr_t               kLegSolverRva        = 0x006EEC00;
constexpr std::array<std::uint8_t, 12> kLegSolverSignature  = { 0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x81, 0xEC, 0x44, 0x04, 0x00, 0x00 };
constexpr std::size_t                  kActorManagerOffset  = 0x118;
constexpr std::size_t                  kManagerPlayerOffset = 0xD0;
constexpr float                        kMaxFootOffset       = 0.35F;
constexpr float                        kLedgeHeight         = 0.7F;  // More is a ledge, not a slope.
constexpr float                        kMaxFootTilt         = 0.57F; // Sine of 35 degrees.
constexpr float                        kFlatGround          = 0.99F;
constexpr float                        kStepRampLength      = 0.35F;

// Longer than one frame at 30 fps, the client's lowest frame-rate setting.
constexpr DWORD kInputFrameTimeoutMs = 40;
// Bounds the frame delay when the input loop stalls.
constexpr DWORD kInputPassTimeoutMs = 8;
// The pacing call updates its counters without sleeping.
constexpr unsigned kInputNoSleepRate = 1000000;

using InputPacingFunction  = void(__thiscall*)(void*, unsigned);
using ButtonRepeatFunction = unsigned(__thiscall*)(void*, unsigned, unsigned);
using KeyRepeatFunction    = void(__thiscall*)(void*, void*, unsigned, unsigned);
using CameraViewFunction   = void(__thiscall*)(void*, float);
using MousePublishFunction = void(__thiscall*)(void*, const std::uint32_t*, unsigned);
using MoveKeysFunction     = unsigned(__thiscall*)(void*, void*, void*);
using MapArrangeFunction   = void*(__thiscall*)(void*, void*, const float*);
using MapUpdateFunction    = void(__thiscall*)(void*);
using BodyPositionFunction = float*(__thiscall*)(void*, float*);
using GroundStepFunction   = void(__thiscall*)(void*, float*);
using MoveWornFunction     = void(__thiscall*)(void*, const float*);
using PoseStepFunction     = void(__thiscall*)(void*, unsigned, unsigned, float);
using LegSolverFunction    = void*(__cdecl*)(void*, const void*, void*);

InputPacingFunction  gOriginalInputPacing  = nullptr;
ButtonRepeatFunction gOriginalButtonRepeat = nullptr;
KeyRepeatFunction    gOriginalKeyRepeat    = nullptr;
MousePublishFunction gOriginalMousePublish = nullptr;
MoveKeysFunction     gOriginalMoveKeys     = nullptr;
CameraViewFunction   gOriginalCameraView   = nullptr;
MapArrangeFunction   gOriginalMapArrange   = nullptr;
MapUpdateFunction    gUpdateMapPicture     = nullptr;
MapUpdateFunction    gOriginalMapTick      = nullptr;
BodyPositionFunction gOriginalBodyPosition = nullptr;
GroundStepFunction   gOriginalGroundStep   = nullptr;
MoveWornFunction     gMoveWorn             = nullptr;
float                gBodyHeight           = 0.0F;
float                gDrawnHeight          = 0.0F;
PoseStepFunction     gOriginalPoseStep     = nullptr;
LegSolverFunction    gSolveLeg             = nullptr;
void*                gPlayerWorn           = nullptr;
HANDLE               gInputFrameEvent      = nullptr;
HANDLE               gInputPassEvent       = nullptr;
std::atomic<bool>    gInputLoopWaiting{ false };
std::atomic<float>   gInputPollMs{ 1000.0F / 30.0F };
std::atomic<bool>    gCameraDragging{ false };
std::atomic<bool>    gMouseMovesForward{ false };

// Called on the input thread only.
void MeasureInputPoll()
{
    static LARGE_INTEGER previous{};
    LARGE_INTEGER        frequency{};
    LARGE_INTEGER        now{};
    QueryPerformanceFrequency(&frequency);
    QueryPerformanceCounter(&now);
    const float elapsed = std::min(50.0F, static_cast<float>(now.QuadPart - previous.QuadPart) * 1000.0F / static_cast<float>(frequency.QuadPart));
    const float average = gInputPollMs.load(std::memory_order_relaxed);
    gInputPollMs.store(average + (elapsed - average) * 0.1F, std::memory_order_relaxed);
    previous = now;
}

void __fastcall HookedInputPacing(void* timer, void*, unsigned rate)
{
    // Without recent frames, such as during loading, keep the client's own pacing.
    static bool framesActive = false;
    SetEvent(gInputPassEvent);
    gInputLoopWaiting.store(framesActive, std::memory_order_release);
    framesActive = WaitForSingleObject(gInputFrameEvent, framesActive ? kInputFrameTimeoutMs : 0) == WAIT_OBJECT_0;
    gInputLoopWaiting.store(false, std::memory_order_release);
    gOriginalInputPacing(timer, framesActive ? kInputNoSleepRate : rate);
    MeasureInputPoll();
}

void ApplyInputRepeat(void* repeat)
{
    const InputRepeatCounts counts = ScaleInputRepeat(gInputPollMs.load(std::memory_order_relaxed));
    auto* const             bytes  = static_cast<std::uint8_t*>(repeat);
    bytes[kRepeatThresholdOffset]  = counts.threshold;
    bytes[kRepeatRestartOffset]    = counts.restart;
}

unsigned __fastcall HookedButtonRepeat(void* repeat, void*, unsigned held, unsigned group)
{
    ApplyInputRepeat(repeat);
    return gOriginalButtonRepeat(repeat, held, group);
}

void __fastcall HookedKeyRepeat(void* repeat, void*, void* keys, unsigned heldMask, unsigned repeatMask)
{
    ApplyInputRepeat(repeat);
    gOriginalKeyRepeat(repeat, keys, heldMask, repeatMask);
}

void __fastcall HookedMousePublish(void* publisher, void*, const std::uint32_t* state, unsigned sequence)
{
    const bool dragging = (state[kMouseButtonsIndex] & kRightMouseButton) != 0;
    gCameraDragging.store(dragging, std::memory_order_relaxed);
    // Only presses that start on the game world count, not on a window.
    static bool         onWorld = false;
    const std::uint32_t held    = state[kMouseButtonsIndex] & kLeftAndRightButtons;
    if (held == 0)
    {
        onWorld = *reinterpret_cast<const std::uintptr_t*>(kPointedElement) == *reinterpret_cast<const std::uintptr_t*>(kDesktopElement) + kElementInputOffset;
    }
    gMouseMovesForward.store(onWorld && held == kLeftAndRightButtons, std::memory_order_relaxed);
    if (dragging)
    {
        // Drags recenter the cursor, so steady movement repeats positions that the client would drop.
        *reinterpret_cast<std::uint32_t*>(static_cast<std::uint8_t*>(publisher) + kPreviousMouseOffset) = ~state[0];
    }
    gOriginalMousePublish(publisher, state, sequence);
}

unsigned __fastcall HookedMoveKeys(void* binding, void*, void* gesture, void* keyboard)
{
    const unsigned moving  = gOriginalMoveKeys(binding, gesture, keyboard);
    auto* const    bytes   = static_cast<std::uint8_t*>(binding);
    auto&          forward = *reinterpret_cast<std::int32_t*>(bytes + kBindingForwardOffset);
    const auto     command = *reinterpret_cast<const std::uintptr_t*>(bytes + kBindingCommandOffset);
    if (command != kMoveCommand || !gMouseMovesForward.load(std::memory_order_relaxed))
    {
        return moving;
    }
    forward = -100;
    return 1;
}

struct CameraDirection
{
    std::array<float, 3> unit{};
    float                length = 0.0F;
};

CameraDirection Normalize(const std::array<float, 3>& value)
{
    const float length = std::sqrt(value[0] * value[0] + value[1] * value[1] + value[2] * value[2]);
    return length > 0.001F ? CameraDirection{ { value[0] / length, value[1] / length, value[2] / length }, length } : CameraDirection{};
}

// Eases rotation only, so the camera does not trail the character.
void EaseCameraDrag(void* camera)
{
    static void*           previousCamera = nullptr;
    static CameraDirection previous;
    static bool            easing = false;

    auto* const     bytes = static_cast<std::uint8_t*>(camera);
    auto* const     eye   = reinterpret_cast<float*>(bytes + kCameraEyeOffset);
    auto* const     focus = reinterpret_cast<float*>(bytes + kCameraFocusOffset);
    const auto      mode  = *reinterpret_cast<const std::uint32_t*>(bytes + kCameraModeOffset);
    CameraDirection next  = Normalize({ eye[0] - focus[0], eye[1] - focus[1], eye[2] - focus[2] });
    const float     blend = *reinterpret_cast<const float*>(bytes + kCameraBlendOffset) / kCameraBlendTime;
    const float     keep  = std::exp(-gInputPollMs.load(std::memory_order_relaxed) / kCameraDragEaseMs);
    easing                = easing || gCameraDragging.load(std::memory_order_relaxed);
    if (easing && blend < keep && camera == previousCamera && previous.length > 0.0F && next.length > 0.0F)
    {
        std::array<float, 3> mixed{};
        float                remaining = 0.0F;
        for (std::size_t axis = 0; axis < mixed.size(); ++axis)
        {
            const float difference = previous.unit[axis] - next.unit[axis];
            mixed[axis]            = next.unit[axis] + difference * keep;
            remaining              = std::max(remaining, std::abs(difference));
        }
        const CameraDirection eased = Normalize(mixed);
        if (eased.length > 0.0F)
        {
            next.unit = eased.unit;
            for (std::size_t axis = 0; axis < mixed.size(); ++axis)
            {
                // First person turns around the eye; its focus is 10 yalms ahead.
                if (mode < 8 && mode % 2 == 1)
                {
                    focus[axis] = eye[axis] - next.unit[axis] * next.length;
                }
                else
                {
                    eye[axis] = focus[axis] + next.unit[axis] * next.length;
                }
            }
        }
        // Finish the last movement after the button is released.
        easing = remaining > 0.0001F;
    }
    previousCamera = camera;
    previous       = next;
}

void __fastcall HookedCameraView(void* camera, void*, float elapsed)
{
    EaseCameraDrag(camera);
    gOriginalCameraView(camera, elapsed);
}

void* __fastcall HookedMapArrange(void* map, void*, void* result, const float* size)
{
    if ((static_cast<const std::uint8_t*>(map)[kMapPendingOffset] & 1) != 0)
    {
        gUpdateMapPicture(map);
    }
    return gOriginalMapArrange(map, result, size);
}

void __fastcall HookedMapTick(void* map, void*)
{
    gOriginalMapTick(map);
    auto* const       bytes   = static_cast<std::uint8_t*>(map);
    const auto* const speed   = reinterpret_cast<const float*>(bytes + kMapScrollSpeedOffset);
    const bool        zooming = *reinterpret_cast<const std::int32_t*>(bytes + kMapZoomStepOffset) >= 0;
    const bool        scrolls = (speed[0] != 0.0F || speed[1] != 0.0F) && !zooming;
    // Zero runs the timer on every frame.
    *reinterpret_cast<std::uint32_t*>(bytes + kMapTickIntervalOffset) = scrolls ? 0 : kMapTickIntervalMs;
}

template <typename Function>
Function VirtualFunction(void* object, std::size_t offset)
{
    return reinterpret_cast<Function>((*static_cast<void***>(object))[offset / sizeof(void*)]);
}

float* __fastcall HookedBodyPosition(void* body, void*, float* position)
{
    float* const result = gOriginalBodyPosition(body, position);
    // Other bodies are too small to hold the last height.
    if (*static_cast<const std::uintptr_t*>(body) != kCharacterBodyVtable)
    {
        return result;
    }
    auto* const bytes      = static_cast<std::uint8_t*>(body);
    auto* const controller = *reinterpret_cast<std::uint8_t**>(bytes + kBodyControllerOffset);
    auto&       lastHeight = *reinterpret_cast<float*>(bytes + kBodyLastHeightOffset);
    auto* const asked      = reinterpret_cast<const float*>(controller + kAskedPositionOffset);
    // The last height is current only for the player, whose body moves with collision.
    if (lastHeight != result[1])
    {
        return result;
    }
    float lift = result[1] - asked[1];
    // Against a wall, the ground is read at a point that the body never reaches.
    if (std::abs(result[0] - asked[0]) + std::abs(result[2] - asked[2]) > 0.001F)
    {
        lift = std::min(lift, gBodyHeight - gDrawnHeight);
    }
    gBodyHeight  = result[1];
    gDrawnHeight = result[1];
    if (lift <= 0.0F || lift >= kMaxBodyLift)
    {
        return result;
    }
    using Getter      = void*(__thiscall*)(void*);
    void* const actor = VirtualFunction<Getter>(controller, 0x70)(controller);
    void* const model = VirtualFunction<Getter>(actor, 0x12C)(actor);
    void* const worn  = model != nullptr ? VirtualFunction<Getter>(model, 0x40)(model) : nullptr;
    if (worn != nullptr)
    {
        // The client already moved the worn objects with the body.
        alignas(16) const float offset[4]{ 0.0F, -lift, 0.0F, 0.0F };
        gMoveWorn(worn, offset);
    }
    result[1] -= lift;
    lastHeight   = result[1];
    gDrawnHeight = result[1];
    return result;
}

struct alignas(16) Bone
{
    float m[4][4];
};

struct Leg
{
    float x;
    float z;
    // The slope along x, the height, and the slope along z.
    float wanted[3];
    float current[3];
};

Leg gLegs[2]{};

float Dot(const float* a, const float* b)
{
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

std::array<float, 3> Cross(const float* a, const float* b)
{
    return { a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0] };
}

int FindBone(void* pose, const char* name)
{
    return VirtualFunction<int(__thiscall*)(void*, const char*)>(pose, 0x0C)(pose, name);
}

int ParentBone(void* pose, int index)
{
    return VirtualFunction<int(__thiscall*)(void*, int)>(pose, 0x18)(pose, index);
}

Bone WorldBone(void* pose, int index)
{
    Bone bone;
    VirtualFunction<void*(__thiscall*)(void*, Bone*, int)>(pose, 0x1C)(pose, &bone, index);
    return bone;
}

Bone LocalBone(void* pose, int index)
{
    Bone bone;
    VirtualFunction<void*(__thiscall*)(void*, Bone*, int)>(pose, 0x28)(pose, &bone, index);
    return bone;
}

void SetLocalBone(void* pose, int index, const Bone& bone)
{
    alignas(16) const float position[4]{ bone.m[3][0], bone.m[3][1], bone.m[3][2], 1.0F };
    VirtualFunction<void(__thiscall*)(void*, int, const Bone*, const float*)>(pose, 0x2C)(pose, index, &bone, position);
}

// Gives a bone the direction of `world`, turned by the angle between two unit vectors.
void TurnBone(void* pose, int index, const Bone& world, const float* from, const float* to)
{
    const auto  turn   = Cross(from, to);
    const float same   = Dot(from, to);
    const Bone  parent = WorldBone(pose, ParentBone(pose, index));
    Bone        local  = LocalBone(pose, index);
    for (int i = 0; i < 3; ++i)
    {
        const float* const row   = world.m[i];
        const auto         side  = Cross(turn.data(), row);
        const float        along = Dot(turn.data(), row) / (1.0F + same);
        float              turned[3];
        for (int j = 0; j < 3; ++j)
        {
            turned[j] = row[j] * same + side[j] + turn[j] * along;
        }
        for (int j = 0; j < 3; ++j)
        {
            // Bones carry the character's size.
            local.m[i][j] = Dot(turned, parent.m[j]) / Dot(parent.m[j], parent.m[j]);
        }
    }
    SetLocalBone(pose, index, local);
}

bool PlaceLegs(void* pose, float elapsed)
{
    const int body = FindBone(pose, "n_hara");
    const int bones[2][3]{ { FindBone(pose, "j_asi_a_l"), FindBone(pose, "j_asi_b_l"), FindBone(pose, "j_asi_d_l") },
                           { FindBone(pose, "j_asi_a_r"), FindBone(pose, "j_asi_b_r"), FindBone(pose, "j_asi_d_r") } };
    if (body < 0 || std::any_of(&bones[0][0], &bones[0][0] + 6, [](int bone)
                                {
                                    return bone < 0;
                                }))
    {
        return false;
    }
    Bone  feet[2];
    float drop  = 0.0F;
    float moved = 0.0F;
    for (int side = 0; side < 2; ++side)
    {
        Leg& leg   = gLegs[side];
        feet[side] = WorldBone(pose, bones[side][2]);
        leg.x      = feet[side].m[3][0];
        leg.z      = feet[side].m[3][2];
        for (int i = 0; i < 3; ++i)
        {
            leg.current[i] += (leg.wanted[i] - leg.current[i]) * std::min(1.0F, elapsed * 10.0F);
            moved += std::abs(leg.current[i]);
        }
        drop = std::min(drop, leg.current[1]);
    }
    if (moved < 0.001F)
    {
        return false;
    }
    // Lower the body until the lowest foot reaches the ground. The other knee bends.
    Bone       local = LocalBone(pose, body);
    const Bone root  = WorldBone(pose, ParentBone(pose, body));
    for (int i = 0; i < 3; ++i)
    {
        local.m[3][i] += drop * root.m[i][1] / Dot(root.m[i], root.m[i]);
    }
    SetLocalBone(pose, body, local);
    for (int side = 0; side < 2; ++side)
    {
        const float* const current = gLegs[side].current;
        const float* const foot    = feet[side].m[3];

        // The target, the knee's axis, and its lowest and highest angles.
        struct alignas(16)
        {
            int   bones[4];
            float target[4];
            float axis[4];
            float low;
            float high;
            float strength;
            float unused;
        } const request{ { bones[side][0], bones[side][1], bones[side][2] }, { foot[0], foot[1] + current[1], foot[2], 1.0F }, { 0.0F, 0.0F, 1.0F }, 0.0F, 180.0F, 1.0F };

        alignas(16) std::uint8_t result[0x40];
        gSolveLeg(result, &request, pose);
        const float up[3]{ 0.0F, 1.0F, 0.0F };
        const float slope[3]{ current[0], std::sqrt(1.0F - current[0] * current[0] - current[2] * current[2]), current[2] };
        TurnBone(pose, bones[side][2], feet[side], up, slope);
    }
    return true;
}

// The cloth slides off a thigh that is raised high. Lay it along the thigh again.
void PlaceCloth(void* pose)
{
    static constexpr const char* names[2][4]{ { "j_asi_a_l", "j_asi_b_l", "j_maedare_l", "j_pch_f_l" }, { "j_asi_a_r", "j_asi_b_r", "j_maedare_r", "j_pch_f_r" } };
    for (const auto& side : names)
    {
        const Bone  hip  = WorldBone(pose, FindBone(pose, side[0]));
        const Bone  knee = WorldBone(pose, FindBone(pose, side[1]));
        float       thigh[3]{ knee.m[3][0] - hip.m[3][0], knee.m[3][1] - hip.m[3][1], knee.m[3][2] - hip.m[3][2] };
        const float length = std::sqrt(Dot(thigh, thigh));
        for (float& value : thigh)
        {
            value /= length;
        }
        // From nothing at 20 degrees to all of it at 45.
        const float follow = std::clamp((0.940F + thigh[1]) / (0.940F - 0.707F), 0.0F, 1.0F);
        for (const char* const name : { side[2], side[3] })
        {
            const int index = FindBone(pose, name);
            if (index < 0)
            {
                continue;
            }
            const Bone  cloth = WorldBone(pose, index);
            const float size  = std::sqrt(Dot(cloth.m[0], cloth.m[0]));
            const float from[3]{ cloth.m[0][0] / size, cloth.m[0][1] / size, cloth.m[0][2] / size };
            // Nearly opposite directions have no clear way to turn.
            if (Dot(from, thigh) < -0.9F)
            {
                continue;
            }
            float to[3];
            for (int i = 0; i < 3; ++i)
            {
                to[i] = from[i] + (thigh[i] - from[i]) * follow;
            }
            const float toLength = std::sqrt(Dot(to, to));
            for (float& value : to)
            {
                value /= toLength;
            }
            TurnBone(pose, index, cloth, from, to);
        }
    }
    // Update the bones that hang from the cloth.
    VirtualFunction<void(__thiscall*)(void*)>(pose, 0x38)(pose);
}

void __fastcall HookedPoseStep(void* worn, void*, unsigned first, unsigned count, float elapsed)
{
    void* const pose   = *reinterpret_cast<void**>(static_cast<std::uint8_t*>(worn) + kWornPoseOffset);
    const bool  placed = worn == gPlayerWorn && pose != nullptr && PlaceLegs(pose, elapsed);
    gOriginalPoseStep(worn, first, count, elapsed);
    if (placed)
    {
        PlaceCloth(pose);
    }
}

void ReadGroundUnderFeet(void* actor)
{
    auto* const manager = *reinterpret_cast<std::uint8_t**>(static_cast<std::uint8_t*>(actor) + kActorManagerOffset);
    if (manager == nullptr || *reinterpret_cast<void**>(manager + kManagerPlayerOffset) != actor)
    {
        return;
    }
    using Getter            = void*(__thiscall*)(void*);
    void* const model       = VirtualFunction<Getter>(actor, 0x12C)(actor);
    gPlayerWorn             = model != nullptr ? VirtualFunction<Getter>(model, 0x40)(model) : nullptr;
    static float      lastX = 0.0F;
    static float      lastZ = 0.0F;
    alignas(16) float at[4];
    VirtualFunction<float*(__thiscall*)(void*, float*)>(actor, 0x88)(actor, at);
    const bool standing = at[0] == lastX && at[2] == lastZ;
    lastX               = at[0];
    lastZ               = at[2];
    // The result holds the point at 0 and the ground's direction at 4.
    const auto readGround = [&](float x, float z, float* hit)
    {
        alignas(16) float position[4]{ x, at[1], z, 1.0F };
        return VirtualFunction<bool(__thiscall*)(void*, float*, float*)>(actor, 0x29C)(actor, position, hit);
    };
    for (Leg& leg : gLegs)
    {
        std::fill_n(leg.wanted, 3, 0.0F);
        alignas(16) float hit[32];
        if (!standing || !readGround(leg.x, leg.z, hit) || std::abs(hit[1] - at[1]) > kLedgeHeight)
        {
            continue;
        }
        const float slope = std::hypot(hit[4], hit[6]);
        if (hit[5] < kFlatGround)
        {
            // An invisible ramp covers a step. Between two flat floors, use the lower one.
            const float       x = hit[4] / slope * kStepRampLength;
            const float       z = hit[6] / slope * kStepRampLength;
            alignas(16) float below[32];
            alignas(16) float above[32];
            if (readGround(leg.x + x, leg.z + z, below) && readGround(leg.x - x, leg.z - z, above) && below[5] > kFlatGround && above[5] > kFlatGround && above[1] > below[1] && above[1] - below[1] < kMaxFootOffset)
            {
                leg.wanted[1] = std::max(below[1] - at[1], -kMaxFootOffset);
                continue;
            }
        }
        const float tilt = kMaxFootTilt / std::max(slope, kMaxFootTilt);
        leg.wanted[0]    = hit[4] * tilt;
        leg.wanted[1]    = std::clamp(hit[1] - at[1], -kMaxFootOffset, kMaxFootOffset);
        leg.wanted[2]    = hit[6] * tilt;
    }
}

void __fastcall HookedGroundStep(void* actor, void*, float* position)
{
    // From the drawn height, the client would refuse steps that the body has climbed.
    if (position[1] == gDrawnHeight)
    {
        alignas(16) float current[4];
        VirtualFunction<float*(__thiscall*)(void*, float*)>(actor, 0x88)(actor, current);
        void* const node = *reinterpret_cast<void**>(static_cast<std::uint8_t*>(actor) + kActorNodeOffset);
        current[1]       = gBodyHeight;
        position[1]      = gBodyHeight;
        VirtualFunction<void(__thiscall*)(void*, const float*)>(node, 0x3C)(node, current);
    }
    gOriginalGroundStep(actor, position);
    ReadGroundUnderFeet(actor);
}

template <std::size_t Size>
void* ResolveInputTarget(std::uintptr_t rva, const std::array<std::uint8_t, Size>& signature)
{
    HMODULE image  = GetModuleHandleW(nullptr);
    void*   target = reinterpret_cast<unsigned char*>(image) + rva;
    return IsModuleCodeAddress(target, image) && std::memcmp(target, signature.data(), signature.size()) == 0
               ? target
               : nullptr;
}

} // namespace

void InstallFrameInput()
{
    struct InputHook
    {
        void*  target;
        void*  detour;
        void** original;
    };

    const std::array hooks{
        InputHook{ ResolveInputTarget(kButtonRepeatRva, kButtonRepeatSignature), reinterpret_cast<void*>(&HookedButtonRepeat), reinterpret_cast<void**>(&gOriginalButtonRepeat) },
        InputHook{ ResolveInputTarget(kKeyRepeatRva, kKeyRepeatSignature), reinterpret_cast<void*>(&HookedKeyRepeat), reinterpret_cast<void**>(&gOriginalKeyRepeat) },
        InputHook{ ResolveInputTarget(kCameraViewRva, kCameraViewSignature), reinterpret_cast<void*>(&HookedCameraView), reinterpret_cast<void**>(&gOriginalCameraView) },
        InputHook{ ResolveInputTarget(kMousePublishRva, kMousePublishSignature), reinterpret_cast<void*>(&HookedMousePublish), reinterpret_cast<void**>(&gOriginalMousePublish) },
        InputHook{ ResolveInputTarget(kMoveKeysRva, kMoveKeysSignature), reinterpret_cast<void*>(&HookedMoveKeys), reinterpret_cast<void**>(&gOriginalMoveKeys) },
        InputHook{ ResolveInputTarget(kMapArrangeRva, kMapArrangeSignature), reinterpret_cast<void*>(&HookedMapArrange), reinterpret_cast<void**>(&gOriginalMapArrange) },
        InputHook{ ResolveInputTarget(kMapTickRva, kMapTickSignature), reinterpret_cast<void*>(&HookedMapTick), reinterpret_cast<void**>(&gOriginalMapTick) },
        InputHook{ ResolveInputTarget(kBodyPositionRva, kBodyPositionSignature), reinterpret_cast<void*>(&HookedBodyPosition), reinterpret_cast<void**>(&gOriginalBodyPosition) },
        InputHook{ ResolveInputTarget(kGroundStepRva, kGroundStepSignature), reinterpret_cast<void*>(&HookedGroundStep), reinterpret_cast<void**>(&gOriginalGroundStep) },
        InputHook{ ResolveInputTarget(kPoseStepRva, kPoseStepSignature), reinterpret_cast<void*>(&HookedPoseStep), reinterpret_cast<void**>(&gOriginalPoseStep) },
        InputHook{ ResolveInputTarget(kInputPacingRva, kInputPacingSignature), reinterpret_cast<void*>(&HookedInputPacing), reinterpret_cast<void**>(&gOriginalInputPacing) },
    };
    for (const InputHook& hook : hooks)
    {
        if (hook.target == nullptr)
        {
            return;
        }
    }
    gUpdateMapPicture = reinterpret_cast<MapUpdateFunction>(ResolveInputTarget(kMapPictureRva, kMapPictureSignature));
    gMoveWorn         = reinterpret_cast<MoveWornFunction>(ResolveInputTarget(kMoveWornRva, kMoveWornSignature));
    gSolveLeg         = reinterpret_cast<LegSolverFunction>(ResolveInputTarget(kLegSolverRva, kLegSolverSignature));
    if (gUpdateMapPicture == nullptr || gMoveWorn == nullptr || gSolveLeg == nullptr)
    {
        return;
    }
    gInputFrameEvent = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    gInputPassEvent  = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    bool installed   = gInputFrameEvent != nullptr && gInputPassEvent != nullptr;
    for (const InputHook& hook : hooks)
    {
        installed = installed && MH_CreateHook(hook.target, hook.detour, hook.original) == MH_OK;
    }
    for (const InputHook& hook : hooks)
    {
        installed = installed && MH_EnableHook(hook.target) == MH_OK;
    }
    if (!installed)
    {
        for (const InputHook& hook : hooks)
        {
            MH_RemoveHook(hook.target);
        }
    }
}

void NotifyInputFrame()
{
    if (gInputFrameEvent == nullptr)
    {
        return;
    }
    // The next frame reads the cursor position that this pass publishes.
    const bool waitForPass = gInputLoopWaiting.load(std::memory_order_acquire);
    if (waitForPass)
    {
        ResetEvent(gInputPassEvent);
    }
    SetEvent(gInputFrameEvent);
    if (waitForPass)
    {
        WaitForSingleObject(gInputPassEvent, kInputPassTimeoutMs);
    }
}

void ConfigureBuiltInHotkeys(bool fillMode, bool fps)
{
    gFillModeHotkeyEnabled = fillMode;
    gFpsHotkeyEnabled      = fps;
}

bool InstallInputBoundary(HWND window, BahamutRuntimeTelemetry* telemetry, AddonHost* addonHost, NativePluginHost* nativePluginHost)
{
    if (window == nullptr || gOriginalWindowProcedure != nullptr)
    {
        return window != nullptr && gOriginalWindowProcedure != nullptr;
    }

    constexpr const wchar_t* moduleNames[] = {
        L"xinput1_3.dll", L"xinput1_4.dll", L"xinput9_1_0.dll"
    };
    HMODULE xinput = nullptr;
    for (const wchar_t* name : moduleNames)
    {
        xinput = GetModuleHandleW(name);
        if (xinput == nullptr)
            xinput = LoadLibraryW(name);
        if (xinput != nullptr)
        {
            break;
        }
    }
    void*      getState   = xinput == nullptr ? nullptr
                                              : reinterpret_cast<void*>(GetProcAddress(xinput, "XInputGetState"));
    void*      padUpdate  = ResolvePadTarget("BahamutTestPadUpdate", kPadUpdateRva);
    const bool hotSwap    = EnvironmentFlagEnabled(L"BAHAMUT_CONTROLLER_HOTSWAP");
    void*      padRefresh = hotSwap ? ResolvePadTarget("BahamutTestPadRefresh", kPadRefreshRva) : nullptr;
    if (hotSwap && (padRefresh == nullptr || !IsModuleCodeAddress(padRefresh, GetModuleHandleW(nullptr))))
        return false;
    gHotSwap.refresh             = reinterpret_cast<PadRefreshFunction>(padRefresh);
    void* retailKeyboardCallback = ResolveRetailKeyboardCallbackTarget();
    if (getState == nullptr || !IsModuleCodeAddress(getState, xinput) || padUpdate == nullptr || retailKeyboardCallback == nullptr || !IsModuleCodeAddress(padUpdate, GetModuleHandleW(nullptr)) || !IsModuleCodeAddress(retailKeyboardCallback, GetModuleHandleW(nullptr)))
    {
        return false;
    }
    gXInputGetState = reinterpret_cast<XInputGetStateFunction>(getState);
    if (MH_CreateHook(padUpdate, reinterpret_cast<void*>(&HookedPadUpdate), reinterpret_cast<void**>(&gOriginalPadUpdate)) != MH_OK)
    {
        gXInputGetState    = nullptr;
        gHotSwap.refresh   = nullptr;
        gOriginalPadUpdate = nullptr;
        return false;
    }
    if (MH_CreateHook(retailKeyboardCallback, reinterpret_cast<void*>(&HookedRetailKeyboardCallback), reinterpret_cast<void**>(&gOriginalRetailKeyboardCallback)) != MH_OK)
    {
        MH_RemoveHook(padUpdate);
        gXInputGetState                 = nullptr;
        gHotSwap.refresh                = nullptr;
        gOriginalPadUpdate              = nullptr;
        gOriginalRetailKeyboardCallback = nullptr;
        return false;
    }
    if (MH_QueueEnableHook(padUpdate) != MH_OK || MH_QueueEnableHook(retailKeyboardCallback) != MH_OK || MH_ApplyQueued() != MH_OK)
    {
        MH_DisableHook(padUpdate);
        MH_DisableHook(retailKeyboardCallback);
        MH_RemoveHook(padUpdate);
        MH_RemoveHook(retailKeyboardCallback);
        gXInputGetState                 = nullptr;
        gHotSwap.refresh                = nullptr;
        gOriginalPadUpdate              = nullptr;
        gOriginalRetailKeyboardCallback = nullptr;
        return false;
    }

    const LONG_PTR original = EnvironmentFlagEnabled(L"BAHAMUT_TEST_INPUT_BOUNDARY_FAILURE")
                                  ? 0
                                  : SetWindowLongPtrW(window, GWLP_WNDPROC, reinterpret_cast<LONG_PTR>(&OverlayWindowProcedure));
    if (original == 0)
    {
        MH_DisableHook(padUpdate);
        MH_DisableHook(retailKeyboardCallback);
        MH_RemoveHook(padUpdate);
        MH_RemoveHook(retailKeyboardCallback);
        gXInputGetState                 = nullptr;
        gHotSwap.refresh                = nullptr;
        gOriginalPadUpdate              = nullptr;
        gOriginalRetailKeyboardCallback = nullptr;
        RecordTestResult(gXInputGetState == nullptr && gOriginalPadUpdate == nullptr && gOriginalRetailKeyboardCallback == nullptr && gOriginalWindowProcedure == nullptr
                             ? "input_boundary_rollback=ok\n"
                             : "input_boundary_rollback=failed\n");
        return false;
    }
    gOriginalWindowProcedure = reinterpret_cast<WNDPROC>(original);
    gTelemetry               = telemetry;
    gAddonHost               = addonHost;
    gNativePluginHost        = nativePluginHost;
    gActivationMessage       = RegisterWindowMessageW(L"BahamutNativePluginActivation");
    gInputWindow             = window;
    if (hotSwap)
    {
        DEV_BROADCAST_DEVICEINTERFACE_W filter{};
        filter.dbcc_size              = sizeof(filter);
        filter.dbcc_devicetype        = DBT_DEVTYP_DEVICEINTERFACE;
        filter.dbcc_classguid         = kWineXInputInterface;
        gControllerDeviceNotification = RegisterDeviceNotificationW(window, &filter, DEVICE_NOTIFY_WINDOW_HANDLE);
        if (gControllerDeviceNotification == nullptr)
            OutputDebugStringA("Bahamut controller: device notifications unavailable; using slot polling\n");
    }
    InterlockedExchange(&gInputWindowActive,
                        GetForegroundWindow() == window ? 1 : 0);
    if (GetForegroundWindow() == window)
    {
        bool consumed = false;
        gNativePluginHost->OnWindowMessage(
            window, WM_ACTIVATE, WA_ACTIVE, 0, consumed);
    }
    return gOriginalWindowProcedure != nullptr;
}

void RefreshNativePluginActivation()
{
    const HWND window = gInputWindow;
    if (window != nullptr && gActivationMessage != 0)
    {
        PostMessageW(window, gActivationMessage, 0, 0);
    }
}

void EnableOverlay()
{
    InterlockedExchange(&gOverlayVisible, 1);
}

void DisableOverlay()
{
    SetOverlayVisible(false);
}

bool IsOverlayVisible()
{
    return InterlockedCompareExchange(&gOverlayVisible, 0, 0) != 0;
}

void SetOverlayMenuInput(bool mouse, bool keyboard)
{
    gMenuMouse.store(mouse, std::memory_order_release);
    gMenuKeyboard.store(keyboard, std::memory_order_release);
}

void UpdateControllerObservation()
{
    if (gXInputGetState == nullptr)
    {
        return;
    }
    std::array<ControllerPresence, kControllerSlotCount> controllers{};
    ++gControllerPollFrame;
    for (DWORD index = 0; index < gControllerConnected.size(); ++index)
    {
        const bool shouldPoll = gControllerConnected[index] || gControllerPollFrame % kDisconnectedControllerPollFrames == 0;
        if (shouldPoll)
        {
            XINPUT_STATE state{};
            gControllerConnected[index] = gXInputGetState(
                                              index, &state) == ERROR_SUCCESS;
            if (gControllerConnected[index])
            {
                gControllerPacketNumbers[index] = state.dwPacketNumber;
            }
        }
        controllers[index].connected = gControllerConnected[index];
        if (controllers[index].connected)
        {
            controllers[index].packetNumber = gControllerPacketNumbers[index];
        }
    }
    const ClientPadSnapshot directInput     = gDirectInputMailbox.Snapshot();
    controllers[kDirectInputControllerSlot] = {
        directInput.connected,
        directInput.packetNumber
    };

    const int previous = gControllerSelection.Active();
    const int active   = gControllerSelection.Update(controllers);
    if (active != previous && gTelemetry != nullptr)
    {
        InterlockedIncrement(&gTelemetry->controllerSwitchCount);
    }
}
