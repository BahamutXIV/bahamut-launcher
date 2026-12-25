#pragma once

#include <cstdint>
#include <string>
#include <string_view>

// The icon tray's layout with the added icons, or nothing if it is not the expected one.
std::string AddMenuIcons(std::string_view layout);
// Sets what an added icon shows, and its help text. Returns whether the pointer is over it.
// Requires the game thread and AreGameElementsSupported.
bool UpdateMenuIcon(std::uint32_t mainModule, const std::string& name, const char* text, const char* opacity, const char* help);
