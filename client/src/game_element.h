#pragma once

#include <cstddef>
#include <cstdint>

// Copies client memory. Returns false on an unreadable address.
bool ReadClient(void* context, std::uint32_t address, void* output, std::size_t bytes) noexcept;
// Whether the client functions below are the expected ones. Check before the first use.
bool AreGameElementsSupported();
// Sets a property of an interface element from its layout text. Requires the game thread.
void SetElementProperty(std::uint32_t element, const char* property, const char* value);
// Whether a true-or-false property of an interface element is true. Requires the game thread.
bool IsElementProperty(std::uint32_t element, const char* property);
