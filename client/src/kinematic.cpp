#include "kinematic.h"

#include "game_hook.h"
#include "skeleton.h"
#include "sprint.h"

#include <algorithm>
#include <array>
#include <cmath>

namespace
{

// FUN_00AEEC00: bends a hip and a knee so that the foot reaches a point.
constexpr std::uintptr_t kLegSolver          = 0x00AEEC00;
constexpr GameSignature  kLegSolverSignature = { 0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x81, 0xEC, 0x44, 0x04, 0x00, 0x00 };

constexpr std::size_t kWornPoseOffset = 0x38;
constexpr float       kMaxFootOffset  = 0.35F;
constexpr float       kLedgeHeight    = 0.7F;  // More is a ledge, not a slope.
constexpr float       kMaxFootTilt    = 0.57F; // Sine of 35 degrees.
constexpr float       kFlatGround     = 0.99F;
constexpr float       kStepRampLength = 0.35F;

using PoseStepFunction = void(__thiscall*)(void*, unsigned, unsigned, float);

PoseStepFunction gOriginalPoseStep = nullptr;
void*            gPlayerWorn       = nullptr;

struct Leg
{
    float x;
    float z;
    // The slope along x, the height, and the slope along z.
    float wanted[3];
    float current[3];
};

Leg gLegs[2]{};

bool PlaceLegs(void* pose, float elapsed)
{
    const int body = FindBone(pose, "n_hara");
    const int bones[2][3]{ { FindBone(pose, "j_asi_a_l"), FindBone(pose, "j_asi_b_l"), FindBone(pose, "j_asi_d_l") },
                           { FindBone(pose, "j_asi_a_r"), FindBone(pose, "j_asi_b_r"), FindBone(pose, "j_asi_d_r") } };
    if (body < 0 || std::any_of(&bones[0][0], &bones[0][0] + 6, [](int bone)
                                {
                                    return bone < 0;
                                }))
    {
        return false;
    }
    Bone  feet[2];
    float drop  = 0.0F;
    float moved = 0.0F;
    for (int side = 0; side < 2; ++side)
    {
        Leg& leg   = gLegs[side];
        feet[side] = WorldBone(pose, bones[side][2]);
        leg.x      = feet[side].m[3][0];
        leg.z      = feet[side].m[3][2];
        for (int i = 0; i < 3; ++i)
        {
            leg.current[i] += (leg.wanted[i] - leg.current[i]) * std::min(1.0F, elapsed * 10.0F);
            moved += std::abs(leg.current[i]);
        }
        drop = std::min(drop, leg.current[1]);
    }
    if (moved < 0.001F)
    {
        return false;
    }
    // Lower the body until the lowest foot reaches the ground. The other knee bends.
    RaiseBody(pose, body, drop);
    for (int side = 0; side < 2; ++side)
    {
        const float* const current = gLegs[side].current;
        const float* const foot    = feet[side].m[3];
        PlaceFoot(pose, bones[side], foot[0], foot[1] + current[1], foot[2]);
        const float up[3]{ 0.0F, 1.0F, 0.0F };
        const float slope[3]{ current[0], std::sqrt(1.0F - current[0] * current[0] - current[2] * current[2]), current[2] };
        TurnBone(pose, bones[side][2], feet[side], up, slope);
    }
    return true;
}

// The cloth slides off a thigh that is raised high. Lay it along the thigh again.
void PlaceCloth(void* pose)
{
    static constexpr const char* names[2][4]{ { "j_asi_a_l", "j_asi_b_l", "j_maedare_l", "j_pch_f_l" }, { "j_asi_a_r", "j_asi_b_r", "j_maedare_r", "j_pch_f_r" } };
    for (const auto& side : names)
    {
        const Bone  hip  = WorldBone(pose, FindBone(pose, side[0]));
        const Bone  knee = WorldBone(pose, FindBone(pose, side[1]));
        float       thigh[3]{ knee.m[3][0] - hip.m[3][0], knee.m[3][1] - hip.m[3][1], knee.m[3][2] - hip.m[3][2] };
        const float length = std::sqrt(Dot(thigh, thigh));
        for (float& value : thigh)
        {
            value /= length;
        }
        // From nothing at 20 degrees to all of it at 45.
        const float follow = std::clamp((0.940F + thigh[1]) / (0.940F - 0.707F), 0.0F, 1.0F);
        for (const char* const name : { side[2], side[3] })
        {
            const int index = FindBone(pose, name);
            if (index < 0)
            {
                continue;
            }
            const Bone  cloth = WorldBone(pose, index);
            const float size  = std::sqrt(Dot(cloth.m[0], cloth.m[0]));
            const float from[3]{ cloth.m[0][0] / size, cloth.m[0][1] / size, cloth.m[0][2] / size };
            // Nearly opposite directions have no clear way to turn.
            if (Dot(from, thigh) < -0.9F)
            {
                continue;
            }
            float to[3];
            for (int i = 0; i < 3; ++i)
            {
                to[i] = from[i] + (thigh[i] - from[i]) * follow;
            }
            const float toLength = std::sqrt(Dot(to, to));
            for (float& value : to)
            {
                value /= toLength;
            }
            TurnBone(pose, index, cloth, from, to);
        }
    }
    // Update the bones that hang from the cloth.
    VirtualFunction<void(__thiscall*)(void*)>(pose, 0x38)(pose);
}

void __fastcall HookedPoseStep(void* worn, void*, unsigned first, unsigned count, float elapsed)
{
    void* const pose   = *reinterpret_cast<void**>(static_cast<std::uint8_t*>(worn) + kWornPoseOffset);
    const bool  placed = worn == gPlayerWorn && pose != nullptr && PlaceLegs(pose, elapsed);
    if (worn == gPlayerWorn && pose != nullptr)
    {
        PoseSprint(pose, elapsed);
    }
    gOriginalPoseStep(worn, first, count, elapsed);
    if (placed)
    {
        PlaceCloth(pose);
    }
}

} // namespace

void InstallKinematic()
{
    const std::array hooks{
        // FUN_00AC9880: moves the cloth of a character once its animation is ready.
        GameHook{ 0x00AC9880, { 0x8B, 0x44, 0x24, 0x08, 0x85, 0xC0, 0x57, 0x8B, 0xF9, 0x76, 0x2F, 0x53 }, reinterpret_cast<void*>(&HookedPoseStep), reinterpret_cast<void**>(&gOriginalPoseStep) },
    };
    if (MatchesSignature(kLegSolver, kLegSolverSignature))
    {
        gSolveLeg = reinterpret_cast<LegSolverFunction>(kLegSolver);
        InstallGameHooks(hooks);
    }
}

void UpdateLegs(void* actor)
{
    using Getter            = void*(__thiscall*)(void*);
    void* const model       = VirtualFunction<Getter>(actor, 0x12C)(actor);
    gPlayerWorn             = model != nullptr ? VirtualFunction<Getter>(model, 0x40)(model) : nullptr;
    static float      lastX = 0.0F;
    static float      lastZ = 0.0F;
    alignas(16) float at[4];
    VirtualFunction<float*(__thiscall*)(void*, float*)>(actor, 0x88)(actor, at);
    const bool standing = at[0] == lastX && at[2] == lastZ;
    lastX               = at[0];
    lastZ               = at[2];
    // The result holds the point at 0 and the ground's direction at 4.
    const auto readGround = [&](float x, float z, float* hit)
    {
        alignas(16) float position[4]{ x, at[1], z, 1.0F };
        return VirtualFunction<bool(__thiscall*)(void*, float*, float*)>(actor, 0x29C)(actor, position, hit);
    };
    for (Leg& leg : gLegs)
    {
        std::fill_n(leg.wanted, 3, 0.0F);
        alignas(16) float hit[32];
        if (!standing || !readGround(leg.x, leg.z, hit) || std::abs(hit[1] - at[1]) > kLedgeHeight)
        {
            continue;
        }
        const float slope = std::hypot(hit[4], hit[6]);
        if (hit[5] < kFlatGround)
        {
            // An invisible ramp covers a step. Between two flat floors, use the lower one.
            const float       x = hit[4] / slope * kStepRampLength;
            const float       z = hit[6] / slope * kStepRampLength;
            alignas(16) float below[32];
            alignas(16) float above[32];
            if (readGround(leg.x + x, leg.z + z, below) && readGround(leg.x - x, leg.z - z, above) && below[5] > kFlatGround && above[5] > kFlatGround && above[1] > below[1] && above[1] - below[1] < kMaxFootOffset)
            {
                leg.wanted[1] = std::max(below[1] - at[1], -kMaxFootOffset);
                continue;
            }
        }
        const float tilt = kMaxFootTilt / std::max(slope, kMaxFootTilt);
        leg.wanted[0]    = hit[4] * tilt;
        leg.wanted[1]    = std::clamp(hit[1] - at[1], -kMaxFootOffset, kMaxFootOffset);
        leg.wanted[2]    = hit[6] * tilt;
    }
}
