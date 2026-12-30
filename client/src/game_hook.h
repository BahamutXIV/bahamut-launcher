#pragma once

#include "fault_guard.h"

#include <MinHook.h>

#include <array>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <span>

template <typename Function>
Function VirtualFunction(void* object, std::size_t offset)
{
    return reinterpret_cast<Function>((*static_cast<void***>(object))[offset / sizeof(void*)]);
}

// The first bytes of a client function.
using GameSignature = std::array<std::uint8_t, 12>;

struct GameHook
{
    std::uintptr_t address;
    GameSignature  signature;
    void*          detour;
    void**         original;
};

inline bool MatchesSignature(std::uintptr_t address, const GameSignature& signature)
{
    BAHAMUT_FAULT_TRY
    {
        return std::memcmp(reinterpret_cast<const void*>(address), signature.data(), signature.size()) == 0;
    }
    BAHAMUT_FAULT_EXCEPT
    {
        return false;
    }
}

// Requires an initialized MinHook. Installs all the hooks or none.
inline bool InstallGameHooks(std::span<const GameHook> hooks)
{
    bool installed = true;
    for (const GameHook& hook : hooks)
    {
        installed = installed && MatchesSignature(hook.address, hook.signature) && MH_CreateHook(reinterpret_cast<void*>(hook.address), hook.detour, hook.original) == MH_OK;
    }
    for (const GameHook& hook : hooks)
    {
        installed = installed && MH_EnableHook(reinterpret_cast<void*>(hook.address)) == MH_OK;
    }
    if (!installed)
    {
        for (const GameHook& hook : hooks)
        {
            MH_RemoveHook(reinterpret_cast<void*>(hook.address));
        }
    }
    return installed;
}
