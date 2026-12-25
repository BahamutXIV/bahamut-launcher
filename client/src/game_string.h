#pragma once

#include "game_hook.h"

// The client's string.
struct GameString
{
    alignas(4) std::uint8_t bytes[0x54];
};

// FUN_004489C0: assigns a C string to a client string.
inline constexpr std::uintptr_t kAssignString          = 0x004489C0;
inline constexpr GameSignature  kAssignStringSignature = { 0x53, 0x8B, 0x5C, 0x24, 0x08, 0x56, 0x8B, 0xC3, 0x57, 0x8B, 0xF9, 0x8D };

inline void AssignString(void* string, const char* text)
{
    reinterpret_cast<void(__thiscall*)(void*, const char*)>(kAssignString)(string, text);
}
