#include "game_element.h"

#include "game_string.h"

namespace
{

// The hashed name of a property.
struct PropertyKey
{
    std::uint32_t words[5];
};

// FUN_009108E0: makes a key from a name.
constexpr std::uintptr_t kMakeKey          = 0x009108E0;
constexpr GameSignature  kMakeKeySignature = { 0x56, 0x8B, 0xF1, 0x8B, 0x4C, 0x24, 0x08, 0x8B, 0xC1, 0x57, 0x89, 0x0E };
// FUN_00912850 and FUN_00911020: write and read a property as text.
constexpr std::uintptr_t kSetProperty          = 0x00912850;
constexpr GameSignature  kSetPropertySignature = { 0x6A, 0xFF, 0x68, 0x68, 0x95, 0xEC, 0x00, 0x64, 0xA1, 0x00, 0x00, 0x00 };
constexpr std::uintptr_t kGetProperty          = 0x00911020;
constexpr GameSignature  kGetPropertySignature = { 0x83, 0xEC, 0x28, 0x53, 0x56, 0x57, 0x8B, 0x7C, 0x24, 0x38, 0x83, 0x7F };
// FUN_00445CF0 and FUN_00446F50: construct and destroy a client string.
constexpr std::uintptr_t kMakeString             = 0x00445CF0;
constexpr GameSignature  kMakeStringSignature    = { 0x8B, 0xC1, 0xB9, 0x01, 0x00, 0x00, 0x00, 0x88, 0x48, 0x10, 0x88, 0x48 };
constexpr std::uintptr_t kDestroyString          = 0x00446F50;
constexpr GameSignature  kDestroyStringSignature = { 0x80, 0x79, 0x11, 0x00, 0x75, 0x11, 0x8B, 0x41, 0x04, 0x8B, 0x09, 0x6A };

using PropertyFunction = bool(__thiscall*)(void*, const PropertyKey*, GameString*, int);

void UseProperty(std::uintptr_t function, std::uint32_t element, const char* property, GameString& value)
{
    PropertyKey key{};
    reinterpret_cast<void*(__thiscall*)(PropertyKey*, const char*)>(kMakeKey)(&key, property);
    reinterpret_cast<PropertyFunction>(function)(reinterpret_cast<void*>(static_cast<std::uintptr_t>(element)), &key, &value, 0);
}

} // namespace

bool ReadClient(void*, std::uint32_t address, void* output, std::size_t bytes) noexcept
{
    BAHAMUT_FAULT_TRY
    {
        std::memcpy(output, reinterpret_cast<const void*>(static_cast<std::uintptr_t>(address)), bytes);
        return true;
    }
    BAHAMUT_FAULT_EXCEPT
    {
        return false;
    }
}

bool AreGameElementsSupported()
{
    return MatchesSignature(kMakeKey, kMakeKeySignature) && MatchesSignature(kSetProperty, kSetPropertySignature) && MatchesSignature(kGetProperty, kGetPropertySignature) && MatchesSignature(kMakeString, kMakeStringSignature) && MatchesSignature(kDestroyString, kDestroyStringSignature) && MatchesSignature(kAssignString, kAssignStringSignature);
}

void SetElementProperty(std::uint32_t element, const char* property, const char* value)
{
    BAHAMUT_FAULT_TRY
    {
        GameString text;
        reinterpret_cast<void*(__thiscall*)(void*)>(kMakeString)(&text);
        AssignString(&text, value);
        UseProperty(kSetProperty, element, property, text);
        reinterpret_cast<void(__thiscall*)(void*)>(kDestroyString)(&text);
    }
    BAHAMUT_FAULT_EXCEPT
    {
    }
}

bool IsElementProperty(std::uint32_t element, const char* property)
{
    BAHAMUT_FAULT_TRY
    {
        GameString text;
        reinterpret_cast<void*(__thiscall*)(void*)>(kMakeString)(&text);
        UseProperty(kGetProperty, element, property, text);
        const bool value = **reinterpret_cast<const char* const*>(&text) == 'T';
        reinterpret_cast<void(__thiscall*)(void*)>(kDestroyString)(&text);
        return value;
    }
    BAHAMUT_FAULT_EXCEPT
    {
        return false;
    }
}
