#pragma once

#include <windows.h>

namespace bahamut_loader
{

// The pinned client asserts at 16 CPU bits; see docs/troubleshooting.md.
constexpr DWORD_PTR LimitGameProcessorMask(DWORD_PTR mask)
{
    DWORD_PTR limited = 0;
    unsigned  count   = 0;
    for (DWORD_PTR bit = 1; bit != 0 && count < 15; bit <<= 1)
    {
        if ((mask & bit) != 0)
        {
            limited |= bit;
            ++count;
        }
    }
    return limited;
}

// The pinned client's WinMain calls SetProcessAffinityMask(self, 0xFFFFFFFF),
// which succeeds with 32 or more logical processors and discards the cap.
// `jmp short +0x0D` skips that 15-byte push/call sequence.
inline constexpr DWORD         kAffinityResetSkipRva     = 0x00003698u;
inline constexpr unsigned char kAffinityResetSkipBytes[] = { 0xEB, 0x0D };

} // namespace bahamut_loader
