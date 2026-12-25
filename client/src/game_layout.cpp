#include "game_layout.h"

#include "game_string.h"
#include "menu_icons.h"

#include <string>
#include <string_view>

namespace
{

struct GameBuffer
{
    void* allocator;
    char* begin;
    char* end;
    char* capacity;
};

using DecodeLayoutFunction = unsigned(__cdecl*)(GameString, GameBuffer*);

// FUN_00406280: resizes a client buffer.
constexpr std::uintptr_t kResizeBuffer          = 0x00406280;
constexpr GameSignature  kResizeBufferSignature = { 0x83, 0xEC, 0x08, 0x53, 0x55, 0x56, 0x8B, 0xF1, 0x8B, 0x46, 0x04, 0x85 };

DecodeLayoutFunction gOriginalDecodeLayout = nullptr;

// Adds a row to one of the two layout files of the key menu.
std::string AddRow(std::string_view layout, std::string_view row)
{
    const auto end = layout.rfind("</root>");
    return end == std::string_view::npos ? std::string() : std::string(layout.substr(0, end)).append(row).append(layout.substr(end));
}

unsigned __cdecl HookedDecodeLayout(GameString name, GameBuffer* buffer)
{
    const unsigned         size = gOriginalDecodeLayout(name, buffer);
    const std::string_view layout(buffer->begin, size);
    std::string            changed;
    if (layout.find("Name=\"Window_ConsoleIconTrayWidget\"") != std::string_view::npos)
    {
        changed = AddMenuIcons(layout);
    }
    else if (layout.find("@replace=ChangeCharaAutoMove1]") != std::string_view::npos)
    {
        changed = AddRow(layout,
                         "<config text=\"Sprint\" remark=\"\""
                         " info1=\"{Binding Source={StaticResource keyinfo_data}, XPath=/root/info[@replace=KeySprint1], Mode=OneWay}\""
                         " info2=\"{Binding Source={StaticResource keyinfo_data}, XPath=/root/info[@replace=KeySprint2], Mode=OneWay}\"/>");
    }
    else if (layout.find("<info replace=\"ChangeCharaAutoMove1\"/>") != std::string_view::npos)
    {
        changed = AddRow(layout, "<info replace=\"KeySprint1\"/><info replace=\"KeySprint2\"/>");
    }
    if (changed.empty())
    {
        return size;
    }
    const auto grown = static_cast<unsigned>(changed.size());
    reinterpret_cast<void(__thiscall*)(GameBuffer*, unsigned, char)>(kResizeBuffer)(buffer, grown, 0);
    std::memcpy(buffer->begin, changed.data(), grown);
    return grown;
}

} // namespace

void InstallGameLayout()
{
    const std::array hooks{
        // FUN_0090FD10: decodes an interface layout file.
        GameHook{ 0x0090FD10, { 0x6A, 0xFF, 0x68, 0xD9, 0x91, 0xEC, 0x00, 0x64, 0xA1, 0x00, 0x00, 0x00 }, reinterpret_cast<void*>(&HookedDecodeLayout), reinterpret_cast<void**>(&gOriginalDecodeLayout) },
    };
    if (MatchesSignature(kResizeBuffer, kResizeBufferSignature))
    {
        InstallGameHooks(hooks);
    }
}
