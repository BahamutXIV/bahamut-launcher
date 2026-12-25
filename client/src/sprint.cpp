#include "sprint.h"

#include "game_element.h"
#include "game_hook.h"
#include "game_layout.h"
#include "menu_icons.h"
#include "skeleton.h"
#include "sprint_key.h"
#include "xhbar_slots.h"

#include <imgui.h>
#include <windows.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <bit>
#include <chrono>
#include <cmath>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <string>
#include <utility>

namespace
{

constexpr ULONGLONG kSprintActiveMs    = 20000;
constexpr ULONGLONG kSprintCooldownMs  = 30000; // Starts when the sprint ends.
constexpr float     kSprintBoost       = 1.5F;
constexpr float     kSprintSpeed       = 7.5F / 30.0F; // The most that the sprint gives, per 30th of a second.
constexpr float     kSprintLegShare    = 0.64F;        // 1.32 times faster.
constexpr float     kSprintRampSeconds = 0.8F;
constexpr float     kSprintLean        = 0.342F; // Sine of 20 degrees.
// The legs play slower than the run. Steps longer by the rest keep the feet from sliding.
constexpr float kSprintLongerStep    = kSprintBoost / (1.0F + (kSprintBoost - 1.0F) * kSprintLegShare) - 1.0F;
constexpr float kSprintBodyDrop      = 0.08F; // Of the leg's length.
constexpr float kSprintArmSwing      = 0.6F;
constexpr float kSprintElbowBend     = 0.35F;
constexpr float kSprintEffectSize    = 0.5F;
constexpr float kSprintEffectOpacity = 0.5F;

// FUN_007A4750: sets the speed of idle (0), walk (1), run (2) or battle run (3), per 30th of a second.
constexpr std::uintptr_t kSetSpeed          = 0x007A4750;
constexpr GameSignature  kSetSpeedSignature = { 0xF3, 0x0F, 0x10, 0x44, 0x24, 0x08, 0x8B, 0x44, 0x24, 0x04, 0xF3, 0x0F };
// FUN_008460A0: plays a loaded effect on a character by its name.
constexpr std::uintptr_t kPlayEffect          = 0x008460A0;
constexpr GameSignature  kPlayEffectSignature = { 0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF8, 0x6A, 0xFF, 0x68, 0x5E, 0x49, 0xEB };

constexpr std::size_t   kActorIdOffset         = 0xDC;
constexpr std::size_t   kActorStateOffset      = 0xB39; // 0 is at rest, 2 is in battle. Others are dead, mounted, sitting or at work.
constexpr std::size_t   kActorMoverOffset      = 0xBF0;
constexpr std::size_t   kActorSpeedsOffset     = 0xCFC;
constexpr std::size_t   kActorClipSpeedsOffset = 0xD3C;
constexpr std::size_t   kActorActionsOffset    = 0x2858;
constexpr std::uint32_t kSprintEffectSound     = 0x615E0008;
// The name of the effect's visible part, and where it is before its size and its color.
constexpr char        kSprintEffectName[]    = "3QBMR9shoot_ws";
constexpr std::size_t kSprintEffectSizeName  = 0x1E9C;
constexpr std::size_t kSprintEffectColorName = 0x1ECC;
// The input interface of the element with the keyboard focus, and its types that take keys:
// the three text boxes, and the text that takes the new key in the key menu.
constexpr std::uintptr_t                kFocusedElement = 0x01357020;
constexpr std::array<std::uintptr_t, 4> kTypingTypes    = { 0x00FC146C, 0x00FCB184, 0x0106EC8C, 0x0106E71C };

struct EffectSize
{
    float position[4];
    float angle[4];
    float scale[4];
};

struct EffectColor
{
    float rgba[4];
    float curves[60];
};

using EffectSizeFunction  = void(__cdecl*)(void*, void*, const EffectSize*);
using EffectColorFunction = void(__cdecl*)(void*, void*, const EffectColor*);
using SoundPlayFunction   = unsigned(__thiscall*)(void*, unsigned, unsigned, float, unsigned, unsigned, float);

EffectSizeFunction  gOriginalEffectSize  = nullptr;
EffectColorFunction gOriginalEffectColor = nullptr;
SoundPlayFunction   gOriginalSoundPlay   = nullptr;
bool                gSprintInstalled     = false;

// How far the body leans, and should lean, along x and z.
float gLean[2]{};
float gWantedLean[2]{};

std::filesystem::path      gSprintSettings;
std::atomic<ULONGLONG>     gSprintEffectUntil{ 0 };
std::atomic<ULONGLONG>     gSprintMutedUntil{ 0 };
std::atomic<int>           gSprintButton{ -1 }; // -1 is the left stick press.
std::atomic<std::uint32_t> gPadButtons{ 0 };
std::atomic<bool>          gPadIsXInput{ true };
std::atomic<ULONGLONG>     gSprintStart{ 0 };
std::atomic<bool>          gSprinting{ false };
std::atomic<int>           gActorState{ -1 };

int SprintButton()
{
    const int button = gSprintButton.load(std::memory_order_relaxed);
    return button >= 0 ? button : gPadIsXInput.load(std::memory_order_relaxed) ? 2
                                                                               : 10;
}

unsigned __fastcall HookedSoundPlay(void* sounds, void*, unsigned slot, unsigned sound, float volume, unsigned a, unsigned b, float c)
{
    // The sprint effect borrows a weapon skill's, without its sound.
    if (sound == kSprintEffectSound && GetTickCount64() < gSprintMutedUntil.load(std::memory_order_relaxed))
    {
        gSprintMutedUntil.store(0, std::memory_order_relaxed);
        volume = 0.0F;
    }
    return gOriginalSoundPlay(sounds, slot, sound, volume, a, b, c);
}

// Whether the values of an effect being built are the sprint's.
bool IsSprintEffect(const void* values, std::size_t name)
{
    if (GetTickCount64() >= gSprintEffectUntil.load(std::memory_order_relaxed))
    {
        return false;
    }
    BAHAMUT_FAULT_TRY
    {
        return std::memcmp(static_cast<const char*>(values) - name, kSprintEffectName, sizeof(kSprintEffectName)) == 0;
    }
    BAHAMUT_FAULT_EXCEPT
    {
        return false;
    }
}

void __cdecl HookedEffectSize(void* node, void* unit, const EffectSize* values)
{
    if (!IsSprintEffect(values, kSprintEffectSizeName))
    {
        gOriginalEffectSize(node, unit, values);
        return;
    }
    alignas(16) EffectSize changed = *values;
    for (float& scale : changed.scale)
    {
        scale *= kSprintEffectSize;
    }
    gOriginalEffectSize(node, unit, &changed);
}

void __cdecl HookedEffectColor(void* node, void* unit, const EffectColor* values)
{
    if (!IsSprintEffect(values, kSprintEffectColorName))
    {
        gOriginalEffectColor(node, unit, values);
        return;
    }
    alignas(16) EffectColor changed = *values;
    changed.rgba[3] *= kSprintEffectOpacity;
    gOriginalEffectColor(node, unit, &changed);
}

void PlaySprintEffect(std::uint8_t* actor)
{
    const auto id = *reinterpret_cast<const std::uint32_t*>(actor + kActorIdOffset);

    // The effect's name, the number of targets, the source and the target.
    const struct
    {
        char          name[16];
        std::int32_t  targets;
        std::uint32_t source;
        std::uint32_t target;
    } request{ "shoot_ws", 1, id, id };

    gSprintMutedUntil.store(GetTickCount64() + 1000, std::memory_order_relaxed);
    gSprintEffectUntil.store(GetTickCount64() + 1000, std::memory_order_relaxed);
    reinterpret_cast<bool(__thiscall*)(void*, const void*)>(kPlayEffect)(actor + kActorActionsOffset, &request);
}

void SetSpeed(std::uint8_t* actor, unsigned level, float speed)
{
    reinterpret_cast<void(__thiscall*)(void*, unsigned, float)>(kSetSpeed)(actor + kActorMoverOffset, level, speed);
}

std::uint32_t ReadPointer(std::uint32_t base, std::uint32_t offset)
{
    std::uint32_t value = 0;
    return base != 0 && ReadClient(nullptr, base + offset, &value, sizeof(value)) ? value : 0;
}

// The client's main module.
std::uint32_t MainModule(const void* container)
{
    // The same route as the gear set requests: client/README.md#client-evidence.
    const std::uint32_t engine  = ReadPointer(ReadPointer(static_cast<std::uint32_t>(reinterpret_cast<std::uintptr_t>(container)), 0x518), 0x04);
    const std::uint32_t network = ReadPointer(ReadPointer(ReadPointer(ReadPointer(engine, 0x220), 0x04), 0), 0);
    return network != 0 ? network - 0x10 : 0;
}

bool IsTyping()
{
    if (ImGui::GetCurrentContext() != nullptr && ImGui::GetIO().WantTextInput)
    {
        return true;
    }
    BAHAMUT_FAULT_TRY
    {
        const auto* const element = *reinterpret_cast<const std::uintptr_t* const*>(kFocusedElement);
        return element != nullptr && std::find(kTypingTypes.begin(), kTypingTypes.end(), *element) != kTypingTypes.end();
    }
    BAHAMUT_FAULT_EXCEPT
    {
        return false;
    }
}

// Whether the client holds the player still, as in a dialogue or a cutscene.
bool IsControlLocked(std::uint32_t mainModule)
{
    const auto desktop = bahamut_client::xhbar::ReadDesktop(mainModule, &ReadClient, nullptr);
    return desktop.valid && desktop.locked;
}

bool IsGameActive()
{
    DWORD process = 0;
    GetWindowThreadProcessId(GetForegroundWindow(), &process);
    return process == GetCurrentProcessId();
}

void SaveSprintSettings()
{
    std::error_code error;
    std::filesystem::create_directories(gSprintSettings.parent_path(), error);
    std::ofstream(gSprintSettings) << "button=" << gSprintButton.load(std::memory_order_relaxed) << "\n";
}

std::string SprintButtonName()
{
    static constexpr std::array kNames{ "Start", "Back", "L3", "R3", "LB", "RB", "A", "B", "X", "Y" };
    const int                   button = SprintButton();
    if (gSprintButton.load(std::memory_order_relaxed) < 0)
    {
        return "L3";
    }
    return gPadIsXInput.load(std::memory_order_relaxed) && button < static_cast<int>(kNames.size()) ? kNames[button] : "Button " + std::to_string(button + 1);
}

// The unit vector from one bone to another.
std::array<float, 3> BoneDirection(const Bone& from, const Bone& to)
{
    const float x      = to.m[3][0] - from.m[3][0];
    const float y      = to.m[3][1] - from.m[3][1];
    const float z      = to.m[3][2] - from.m[3][2];
    const float length = std::hypot(x, y, z);
    return { x / length, y / length, z / length };
}

// Turns a bone from one unit vector toward another direction added to it.
void PullBone(void* pose, int index, const std::array<float, 3>& from, const float* toward, float amount)
{
    float       to[3]{ from[0] + toward[0] * amount, from[1] + toward[1] * amount, from[2] + toward[2] * amount };
    const float length = std::hypot(to[0], to[1], to[2]);
    for (float& value : to)
    {
        value /= length;
    }
    TurnBone(pose, index, WorldBone(pose, index), from.data(), to);
}

// Swings an arm (upper arm, forearm and hand) farther along the run, with the elbow more bent.
void SwingArm(void* pose, const std::array<const char*, 3>& names, const float* ahead, float share)
{
    const int upper = FindBone(pose, names[0]);
    const int fore  = FindBone(pose, names[1]);
    const int hand  = FindBone(pose, names[2]);
    if (upper < 0 || fore < 0 || hand < 0)
    {
        return;
    }
    const auto arm = BoneDirection(WorldBone(pose, upper), WorldBone(pose, fore));
    PullBone(pose, upper, arm, ahead, Dot(arm.data(), ahead) * kSprintArmSwing * share);
    const Bone elbow = WorldBone(pose, fore);
    PullBone(pose, fore, BoneDirection(elbow, WorldBone(pose, hand)), BoneDirection(WorldBone(pose, upper), elbow).data(), -kSprintElbowBend * share);
}

// Lowers the body and lengthens the steps along the run.
void StretchSteps(void* pose, const float* ahead, float share)
{
    const int body = FindBone(pose, "n_hara");
    const int legs[2][3]{ { FindBone(pose, "j_asi_a_l"), FindBone(pose, "j_asi_b_l"), FindBone(pose, "j_asi_d_l") },
                          { FindBone(pose, "j_asi_a_r"), FindBone(pose, "j_asi_b_r"), FindBone(pose, "j_asi_d_r") } };
    if (body < 0 || std::any_of(&legs[0][0], &legs[0][0] + 6, [](int bone)
                                {
                                    return bone < 0;
                                }))
    {
        return;
    }
    const auto distance = [](const Bone& from, const Bone& to)
    {
        return std::hypot(to.m[3][0] - from.m[3][0], to.m[3][1] - from.m[3][1], to.m[3][2] - from.m[3][2]);
    };
    const Bone  feet[2]{ WorldBone(pose, legs[0][2]), WorldBone(pose, legs[1][2]) };
    const Bone  knee   = WorldBone(pose, legs[0][1]);
    const float length = distance(WorldBone(pose, legs[0][0]), knee) + distance(knee, feet[0]);
    RaiseBody(pose, body, -length * kSprintBodyDrop * share);
    for (int side = 0; side < 2; ++side)
    {
        const Bone  hip = WorldBone(pose, legs[side][0]);
        float       leg[3]{ feet[side].m[3][0] - hip.m[3][0], feet[side].m[3][1] - hip.m[3][1], feet[side].m[3][2] - hip.m[3][2] };
        const float longer = Dot(leg, ahead) * kSprintLongerStep * share;
        leg[0] += ahead[0] * longer;
        leg[2] += ahead[2] * longer;
        // The knee never locks straight.
        const float reach = std::min(1.0F, length * 0.995F / std::hypot(leg[0], leg[1], leg[2]));
        PlaceFoot(pose, legs[side], hip.m[3][0] + leg[0] * reach, hip.m[3][1] + leg[1] * reach, hip.m[3][2] + leg[2] * reach);
        // The foot keeps its direction.
        const float up[3]{ 0.0F, 1.0F, 0.0F };
        TurnBone(pose, legs[side][2], feet[side], up, up);
    }
}

} // namespace

void InstallSprint()
{
    const std::array hooks{
        // FUN_00BA2900 and FUN_00D5AEB0: set up the size and the color of an effect.
        GameHook{ 0x00BA2900, { 0x81, 0xEC, 0x90, 0x00, 0x00, 0x00, 0x53, 0x8B, 0x9C, 0x24, 0xA0, 0x00 }, reinterpret_cast<void*>(&HookedEffectSize), reinterpret_cast<void**>(&gOriginalEffectSize) },
        GameHook{ 0x00D5AEB0, { 0x6A, 0xFF, 0x68, 0xF1, 0x29, 0xF0, 0x00, 0x64, 0xA1, 0x00, 0x00, 0x00 }, reinterpret_cast<void*>(&HookedEffectColor), reinterpret_cast<void**>(&gOriginalEffectColor) },
        // FUN_007CF100: plays a character's sound at a volume.
        GameHook{ 0x007CF100, { 0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x83, 0xEC, 0x34, 0xA1, 0xB0, 0xA8 }, reinterpret_cast<void*>(&HookedSoundPlay), reinterpret_cast<void**>(&gOriginalSoundPlay) },
    };
    gSprintInstalled = MatchesSignature(kSetSpeed, kSetSpeedSignature) && MatchesSignature(kPlayEffect, kPlayEffectSignature) && AreGameElementsSupported() && InstallGameHooks(hooks);
    if (gSprintInstalled)
    {
        InstallSprintKey();
        InstallGameLayout();
    }
}

void UpdateSprint(void* player)
{
    if (!gSprintInstalled)
    {
        return;
    }
    auto* const actor = static_cast<std::uint8_t*>(player);
    gActorState.store(actor[kActorStateOffset], std::memory_order_relaxed);
    static float share  = 0.0F;
    static float server = 0.0F;
    static float shown  = 0.0F;
    static float clips[4]{};
    static float written[4]{};
    static auto  last      = std::chrono::steady_clock::now();
    const auto   now       = std::chrono::steady_clock::now();
    const float  step      = std::chrono::duration<float>(now - last).count() / kSprintRampSeconds;
    const bool   sprinting = gSprinting.load(std::memory_order_relaxed);
    const bool   resting   = share == 0.0F;
    last                   = now;
    share                  = std::clamp(share + (sprinting ? step : -step), 0.0F, 1.0F);

    const auto* const speeds    = reinterpret_cast<const float*>(actor + kActorSpeedsOffset);
    auto* const       clipSpeed = reinterpret_cast<float*>(actor + kActorClipSpeedsOffset);
    if (!resting || share > 0.0F)
    {
        if (resting || speeds[2] != shown)
        {
            // The server's own speed, which is zero when it holds the player still.
            server = speeds[2];
        }
        const float most  = std::max(server, std::min(server * kSprintBoost, kSprintSpeed));
        shown             = server + (most - server) * share * share * (3.0F - 2.0F * share);
        const float ratio = server > 0.0F ? shown / server : 1.0F;
        for (int level = 2; level <= 3; ++level)
        {
            if (resting || clipSpeed[level] != written[level])
            {
                // The client's own, which it changes when the player mounts.
                clips[level] = clipSpeed[level];
            }
            SetSpeed(actor, level, shown);
            // The client plays the legs at the speed divided by the clip's own.
            written[level]   = clips[level] * ratio / (1.0F + (ratio - 1.0F) * kSprintLegShare);
            clipSpeed[level] = written[level];
        }
    }
    static ULONGLONG played = 0;
    if (const ULONGLONG start = gSprintStart.load(std::memory_order_relaxed); start != played)
    {
        played = start;
        PlaySprintEffect(actor);
    }
    static float      lastX = 0.0F;
    static float      lastZ = 0.0F;
    alignas(16) float at[4];
    VirtualFunction<float*(__thiscall*)(void*, float*)>(player, 0x88)(player, at);
    const float moved = std::hypot(at[0] - lastX, at[2] - lastZ);
    const float lean  = moved > 0.001F && sprinting ? kSprintLean / moved : 0.0F;
    gWantedLean[0]    = (at[0] - lastX) * lean;
    gWantedLean[1]    = (at[2] - lastZ) * lean;
    lastX             = at[0];
    lastZ             = at[2];
}

// Lowers and leans the body into the run, with longer steps and arm swings. The head stays level.
void PoseSprint(void* pose, float elapsed)
{
    const float step = std::min(1.0F, elapsed * 5.0F);
    for (int axis = 0; axis < 2; ++axis)
    {
        gLean[axis] += (gWantedLean[axis] - gLean[axis]) * step;
    }
    // In battle, the hands hold the weapon.
    static float arms = 0.0F;
    arms += ((gActorState.load(std::memory_order_relaxed) == 0 ? 1.0F : 0.0F) - arms) * step;

    const float amount = std::hypot(gLean[0], gLean[1]);
    const int   back   = FindBone(pose, "j_sebo_a");
    const int   chest  = FindBone(pose, "j_sebo_b");
    const int   neck   = FindBone(pose, "j_kubi");
    if (amount < 0.001F || back < 0 || chest < 0 || neck < 0)
    {
        return;
    }
    const float share = amount / kSprintLean;
    const float ahead[3]{ gLean[0] / amount, 0.0F, gLean[1] / amount };
    StretchSteps(pose, ahead, share);
    // Before the lean, which would move the middle of the swing.
    SwingArm(pose, { "j_ude_a_l", "j_ude_b_l", "j_te_l" }, ahead, share * arms);
    SwingArm(pose, { "j_ude_a_r", "j_ude_b_r", "j_te_r" }, ahead, share * arms);

    const float up[3]{ 0.0F, 1.0F, 0.0F };
    const float half[3]{ gLean[0] * 0.5F, std::sqrt(1.0F - amount * amount * 0.25F), gLean[1] * 0.5F };
    const float full[3]{ gLean[0], std::sqrt(1.0F - amount * amount), gLean[1] };
    TurnBone(pose, back, WorldBone(pose, back), up, half);
    TurnBone(pose, chest, WorldBone(pose, chest), up, half);
    TurnBone(pose, neck, WorldBone(pose, neck), full, up);
    // Update the bones that hang from these.
    VirtualFunction<void(__thiscall*)(void*)>(pose, 0x38)(pose);
}

void ConfigureSprint(const std::filesystem::path& file)
{
    gSprintSettings = file;
    std::ifstream input(file);
    for (std::string line; std::getline(input, line);)
    {
        const int button = std::atoi(line.c_str() + line.find('=') + 1);
        if (line.starts_with("button=") && button >= -1 && button < 32)
        {
            gSprintButton.store(button, std::memory_order_relaxed);
        }
    }
}

void UpdateSprintPad(const float* buttons, bool xinput)
{
    std::uint32_t held = 0;
    for (int button = 0; buttons != nullptr && button < 32; ++button)
    {
        held |= buttons[button] > 0.5F ? 1U << button : 0U;
    }
    gPadButtons.store(held, std::memory_order_relaxed);
    gPadIsXInput.store(xinput, std::memory_order_relaxed);
}

// Shows the sprint on its icon. Returns whether the pointer is over it.
bool UpdateSprintIcon(std::uint32_t mainModule, ULONGLONG elapsed, bool binding)
{
    const bool        active  = elapsed < kSprintActiveMs;
    const bool        cooling = !active && elapsed < kSprintActiveMs + kSprintCooldownMs;
    const ULONGLONG   left    = (active ? kSprintActiveMs : kSprintActiveMs + kSprintCooldownMs) - elapsed;
    const std::string seconds = binding ? "?" : active || cooling ? std::to_string((left + 999) / 1000)
                                                                  : "";
    const std::string help    = binding ? "Press a gamepad button.\nRight-click to cancel." : "Click to sprint.\nRight-click to change the gamepad button (" + SprintButtonName() + ").";
    return UpdateMenuIcon(mainModule, "Sprint", seconds.c_str(), cooling ? "0.4" : "1", help.c_str());
}

void StepSprint(const void* container)
{
    const std::uint32_t mainModule = MainModule(container);
    if (!gSprintInstalled || mainModule == 0)
    {
        return;
    }
    static bool         held    = false;
    static bool         typing  = false;
    static bool         binding = false;
    static bool         hovered = false;
    static bool         clicked = false;
    static ULONGLONG    updated = 0;
    const ULONGLONG     now     = GetTickCount64();
    const ULONGLONG     elapsed = now - gSprintStart.load(std::memory_order_relaxed);
    const std::uint32_t buttons = gPadButtons.load(std::memory_order_relaxed);
    if (now - updated >= 100)
    {
        updated = now;
        hovered = UpdateSprintIcon(mainModule, elapsed, binding);
    }
    const int  state = gActorState.load(std::memory_order_relaxed);
    const bool able  = state == 0 || state == 2;
    gSprinting.store(able && elapsed < kSprintActiveMs, std::memory_order_relaxed);

    const bool pointed = hovered && IsGameActive();
    const bool click   = pointed && (GetAsyncKeyState(VK_RBUTTON) & 0x8000) != 0;
    if (click && !clicked)
    {
        binding = !binding;
    }
    clicked = click;
    if (binding && buttons != 0)
    {
        gSprintButton.store(std::countr_zero(buttons), std::memory_order_relaxed);
        SaveSprintSettings();
        binding = false;
        held    = true;
    }

    // The client can end the typing with the same press, so the step after it still counts.
    const bool wasTyping = std::exchange(typing, IsTyping());
    const bool key       = IsSprintKeyDown() && IsGameActive();
    const bool other     = (pointed && (GetAsyncKeyState(VK_LBUTTON) & 0x8000) != 0) || (buttons >> SprintButton() & 1U) != 0;
    const bool down      = key || other;
    const bool pressed   = down && !held && (other || (!typing && !wasTyping));
    if (pressed && elapsed >= kSprintActiveMs + kSprintCooldownMs && able && !IsControlLocked(mainModule))
    {
        gSprintStart.store(now, std::memory_order_relaxed);
    }
    held = down;
}
