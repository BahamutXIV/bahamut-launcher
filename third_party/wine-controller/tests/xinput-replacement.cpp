#include <cstdio>
#include <windows.h>
#include <xinput.h>
using GetState = DWORD(WINAPI*)(DWORD, XINPUT_STATE*);

int main()
{
    auto get = reinterpret_cast<GetState>(GetProcAddress(LoadLibraryW(L"xinput1_3.dll"), "XInputGetState"));
    if (!get)
        return 2;
    unsigned  seen  = 0;
    ULONGLONG start = GetTickCount64();
    while (GetTickCount64() - start < 25000)
    {
        for (DWORD slot = 0; slot < 4; ++slot)
        {
            XINPUT_STATE state{};
            if (get(slot, &state) != ERROR_SUCCESS)
                continue;
            if (state.Gamepad.wButtons & XINPUT_GAMEPAD_A)
                seen |= 1;
            if (state.Gamepad.wButtons & XINPUT_GAMEPAD_B)
                seen |= 2;
            if (state.Gamepad.wButtons & XINPUT_GAMEPAD_DPAD_DOWN)
                seen |= 4;
        }
        Sleep(16);
    }
    std::printf("replacement controller button mask=%u (expected 7)\n", seen);
    return seen == 7 ? 0 : 1;
}
