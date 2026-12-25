#pragma once

// Adds a Sprint row to the Movement tab of the client's key menu.
// Requires an initialized MinHook. On failure the client is unchanged.
void InstallSprintKey();
bool IsSprintKeyDown();
