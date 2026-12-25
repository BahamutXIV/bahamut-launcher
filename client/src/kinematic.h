#pragma once

// Fits the player's legs to the ground, and poses the sprint.
// Requires an initialized MinHook. On failure the client is unchanged.
void InstallKinematic();
// Reads the ground under the feet. Call once per frame with the player's actor.
void UpdateLegs(void* actor);
