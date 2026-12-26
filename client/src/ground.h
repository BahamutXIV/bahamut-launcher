#pragma once

// Keeps the player on the ground on slopes, and reports each of the player's steps.
// Requires an initialized MinHook. On failure the client is unchanged.
void InstallGround();
