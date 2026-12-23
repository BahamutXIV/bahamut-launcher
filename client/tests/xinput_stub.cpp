#include <array>
#include <windows.h>
#include <xinput.h>

namespace
{

std::array<XINPUT_STATE, 4> gStates{};
std::array<bool, 4>         gConnected{ true, false, false, false };

} // namespace

extern "C" DWORD WINAPI StubXInputGetState(DWORD index, XINPUT_STATE* state)
{
    if (index >= gStates.size() || !gConnected[index] || state == nullptr)
    {
        return ERROR_DEVICE_NOT_CONNECTED;
    }
    *state = gStates[index];
    return ERROR_SUCCESS;
}

extern "C" void WINAPI BahamutTestSetXInputState(WORD buttons)
{
    auto& gState = gStates[0];
    ++gState.dwPacketNumber;
    gState.Gamepad          = {};
    gState.Gamepad.wButtons = buttons;
}

extern "C" void WINAPI BahamutTestSetXInputSlot(DWORD index, BOOL connected, WORD buttons, SHORT stick)
{
    if (index >= gStates.size())
        return;
    gConnected[index] = connected != FALSE;
    auto& state       = gStates[index];
    ++state.dwPacketNumber;
    state.Gamepad          = {};
    state.Gamepad.wButtons = buttons;
    state.Gamepad.sThumbLX = stick;
}
