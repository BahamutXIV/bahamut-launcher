#pragma once

#include <filesystem>

// Requires an initialized MinHook. On failure the client is unchanged.
void InstallSprint();
void ConfigureSprint(const std::filesystem::path& file);
// Call once per frame with the player's actor.
void UpdateSprint(void* player);
// Call before the client finishes the player's pose.
void PoseSprint(void* pose, float elapsed);
// Call on each pad update with the pad's 32 buttons, or null without a pad.
void UpdateSprintPad(const float* buttons, bool xinput);
// Call once per frame on the game thread.
void StepSprint(const void* container);
