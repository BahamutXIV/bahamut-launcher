#pragma once

// Fits the player's legs to the ground.
// Requires an initialized MinHook. On failure the client is unchanged.
void InstallKinematic();
bool IsPlayer(const void* actor);
// Does nothing for other actors. Call after each ground step.
void ReadGroundUnderFeet(void* actor);
