// Runs inside the game's Wine prefix: SDL/Wine identities need not match /proc IDs.
#define DIRECTINPUT_VERSION 0x0800
#include <cstdio>
#include <cstring>
#include <cwchar>
#include <dinput.h>
#include <shlobj.h>
#include <windows.h>

namespace
{

constexpr unsigned int kMaxControllers = 64;

struct Enumeration
{
    IDirectInput8A* input;
    unsigned int    count = 0;
    DWORD           products[kMaxControllers]{};
};

bool UsesXInput(IDirectInput8A* input, const GUID& instance)
{
    IDirectInputDevice8A* device = nullptr;
    if (FAILED(input->CreateDevice(instance, &device, nullptr)))
        return false;
    DIPROPGUIDANDPATH path{};
    path.diph.dwSize       = sizeof(path);
    path.diph.dwHeaderSize = sizeof(path.diph);
    path.diph.dwHow        = DIPH_DEVICE;
    bool xinput            = false;
    if (SUCCEEDED(device->GetProperty(DIPROP_GUIDANDPATH, &path.diph)))
    {
        // Match the game's interface marker; SDL retains the original VID/PID.
        CharUpperBuffW(path.wszPath, static_cast<DWORD>(std::wcslen(path.wszPath)));
        xinput = std::wcsstr(path.wszPath, L"&IG_") != nullptr;
    }
    device->Release();
    return xinput;
}

BOOL CALLBACK Report(const DIDEVICEINSTANCEA* device, void* context)
{
    auto& state = *static_cast<Enumeration*>(context);
    if (state.count == kMaxControllers)
        return DIENUM_STOP;
    unsigned int index = 0;
    for (unsigned int i = 0; i < state.count; ++i)
        if (state.products[i] == device->guidProduct.Data1)
            ++index;
    state.products[state.count++] = device->guidProduct.Data1;
    const auto* bytes             = reinterpret_cast<const unsigned char*>(&device->guidInstance);
    std::printf("pad %04lx %04lx %u ", device->guidProduct.Data1 & 0xffff, device->guidProduct.Data1 >> 16, index);
    for (unsigned int i = 0; i < sizeof(GUID); ++i)
        std::printf("%02x", bytes[i]);
    std::printf(" %s\n", UsesXInput(state.input, device->guidInstance) ? "xinput" : "directinput");
    return DIENUM_CONTINUE;
}

int ConfigureWinebus()
{
    HKEY key = nullptr;
    if (RegCreateKeyExW(HKEY_LOCAL_MACHINE, L"System\\CurrentControlSet\\Services\\winebus", 0, nullptr, 0, KEY_SET_VALUE | KEY_QUERY_VALUE, nullptr, &key, nullptr) != ERROR_SUCCESS)
        return 1;
    // Use SDL's standard gamepad mapping for PS, Nintendo, Xbox and Steam pads.
    const wchar_t* names[] = { L"Enable SDL", L"Map Controllers", L"DisableHidraw" };
    const DWORD    enabled = 1;
    bool           ok      = true;
    bool           changed = false;
    for (const auto* name : names)
    {
        DWORD previous = 0, size = sizeof(previous), type = 0;
        if (RegQueryValueExW(key, name, nullptr, &type, reinterpret_cast<BYTE*>(&previous), &size) != ERROR_SUCCESS || type != REG_DWORD || size != sizeof(previous) || previous != enabled)
            changed = true;
        ok = RegSetValueExW(key, name, 0, REG_DWORD, reinterpret_cast<const BYTE*>(&enabled), sizeof(enabled)) == ERROR_SUCCESS && ok;
    }
    RegCloseKey(key);
    if (ok && changed)
        std::printf("settings-changed\n");
    return ok ? 0 : 1;
}

} // namespace

int main(int argc, char** argv)
{
    if (argc == 2 && std::strcmp(argv[1], "--configure") == 0)
        return ConfigureWinebus();
    wchar_t documents[MAX_PATH]{};
    if (FAILED(SHGetFolderPathW(nullptr, CSIDL_PERSONAL, nullptr, SHGFP_TYPE_CURRENT, documents)))
        return 2;
    char utf8[MAX_PATH * 4]{};
    if (!WideCharToMultiByte(CP_UTF8, 0, documents, -1, utf8, sizeof(utf8), nullptr, nullptr))
        return 2;
    std::printf("documents %s\n", utf8);
    IDirectInput8A* input = nullptr;
    if (FAILED(DirectInput8Create(GetModuleHandleW(nullptr), DIRECTINPUT_VERSION, IID_IDirectInput8A, reinterpret_cast<void**>(&input), nullptr)))
        return 3;
    // Match retail's class and flags; only currently attached devices are returned.
    Enumeration   state{ input };
    const HRESULT result = input->EnumDevices(DI8DEVCLASS_GAMECTRL, Report, &state, DIEDFL_ATTACHEDONLY);
    input->Release();
    if (FAILED(result))
        return 4;
    std::printf("complete\n");
    return 0;
}
