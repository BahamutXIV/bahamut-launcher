#include "sprint_key.h"

#include "game_string.h"

#include <windows.h>

#include <cstring>
#include <string>

namespace
{

struct SprintKey
{
    int  code;
    bool alt;
    bool control;
    bool shift;
};

using KeyTextFunction   = void(__thiscall*)(void*, int, void*);
using ApplyKeysFunction = void(__thiscall*)(void*, int, const char*, int);

// FUN_00946CD0: turns a key's name into its virtual key code and modifiers.
constexpr std::uintptr_t kParseKey          = 0x00946CD0;
constexpr GameSignature  kParseKeySignature = { 0x6A, 0xFF, 0x68, 0x15, 0xC6, 0xEC, 0x00, 0x64, 0xA1, 0x00, 0x00, 0x00 };

KeyTextFunction          gOriginalKeyText   = nullptr;
ApplyKeysFunction        gOriginalApplyKeys = nullptr;
std::array<SprintKey, 2> gSprintKeys{};

SprintKey ParseSprintKey(const std::string& name)
{
    SprintKey key{};
    if (!name.empty())
    {
        key.code = reinterpret_cast<int(__cdecl*)(const char*, bool*, bool*, bool*)>(kParseKey)(name.c_str(), &key.alt, &key.control, &key.shift);
    }
    return key;
}

// Writes the default keys of a group. The client then replaces them with the saved ones.
void __fastcall HookedKeyText(void* profile, void*, int group, void* text)
{
    gOriginalKeyText(profile, group, text);
    if (group == 0)
    {
        // First, because a key used twice is taken from the earlier name.
        // The key left of X: Z on QWERTY, W on AZERTY, where Z moves forward.
        const std::string keys = std::string("\"[@KeySprint1$=") + static_cast<char>(MapVirtualKeyW(0x2C, MAPVK_VSC_TO_VK)) + "]\" \"[@KeySprint2$=]\"\n" + *static_cast<const char* const*>(text);
        AssignString(text, keys.c_str());
    }
}

// Reads the chosen keys, and removes their line before the client parses the rest.
void __fastcall HookedApplyKeys(void* profile, void*, int group, const char* text, int length)
{
    if (const char* const end = std::strchr(text, '\n'); text[0] == '"' && end != nullptr)
    {
        const std::string line(text, end);
        const auto        first  = line.find('"', 1);
        const auto        second = line.find('"', first + 1);
        gSprintKeys              = { ParseSprintKey(line.substr(1, first - 1)), ParseSprintKey(line.substr(second + 1, line.size() - second - 2)) };
        length -= static_cast<int>(end + 1 - text);
        text = end + 1;
    }
    gOriginalApplyKeys(profile, group, text, length);
}

bool IsKeyDown(int key)
{
    return (GetAsyncKeyState(key) & 0x8000) != 0;
}

} // namespace

void InstallSprintKey()
{
    const std::array hooks{
        // FUN_0054F340: writes the key settings of a group as text.
        GameHook{ 0x0054F340, { 0x6A, 0xFF, 0x68, 0xFD, 0xC2, 0xE6, 0x00, 0x64, 0xA1, 0x00, 0x00, 0x00 }, reinterpret_cast<void*>(&HookedKeyText), reinterpret_cast<void**>(&gOriginalKeyText) },
        // FUN_0054CAF0: applies that text, after a load or a change.
        GameHook{ 0x0054CAF0, { 0x6A, 0xFF, 0x68, 0x5A, 0xB7, 0xE6, 0x00, 0x64, 0xA1, 0x00, 0x00, 0x00 }, reinterpret_cast<void*>(&HookedApplyKeys), reinterpret_cast<void**>(&gOriginalApplyKeys) },
    };
    if (MatchesSignature(kAssignString, kAssignStringSignature) && MatchesSignature(kParseKey, kParseKeySignature))
    {
        InstallGameHooks(hooks);
    }
}

bool IsSprintKeyDown()
{
    for (const SprintKey& key : gSprintKeys)
    {
        if (key.code != 0 && IsKeyDown(key.code) && IsKeyDown(VK_MENU) == key.alt && IsKeyDown(VK_CONTROL) == key.control && IsKeyDown(VK_SHIFT) == key.shift)
        {
            return true;
        }
    }
    return false;
}
