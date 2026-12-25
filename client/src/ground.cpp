#include "ground.h"

#include "game_hook.h"
#include "kinematic.h"
#include "skeleton.h"
#include "sprint.h"

#include <algorithm>
#include <array>
#include <cmath>

namespace
{

constexpr std::uintptr_t kCharacterBodyVtable  = 0x00FEE210;
constexpr std::size_t    kBodyControllerOffset = 0x48;
constexpr std::size_t    kBodyLastHeightOffset = 0x74;
constexpr std::size_t    kAskedPositionOffset  = 0x10;
constexpr float          kMaxBodyLift          = 1.5F; // More is a drop, not a slope.
constexpr std::size_t    kActorNodeOffset      = 0x0C;
constexpr std::size_t    kActorManagerOffset   = 0x118;
constexpr std::size_t    kManagerPlayerOffset  = 0xD0;

// FUN_00AC9770: moves the physics objects a character wears, such as a bag.
constexpr std::uintptr_t kMoveWorn          = 0x00AC9770;
constexpr GameSignature  kMoveWornSignature = { 0x55, 0x8B, 0xE9, 0x8B, 0x45, 0x08, 0x85, 0xC0, 0x56, 0x57, 0x75, 0x04 };

using BodyPositionFunction = float*(__thiscall*)(void*, float*);
using GroundStepFunction   = void(__thiscall*)(void*, float*);

BodyPositionFunction gOriginalBodyPosition = nullptr;
GroundStepFunction   gOriginalGroundStep   = nullptr;
float                gBodyHeight           = 0.0F;
float                gDrawnHeight          = 0.0F;

float* __fastcall HookedBodyPosition(void* body, void*, float* position)
{
    float* const result = gOriginalBodyPosition(body, position);
    // Other bodies are too small to hold the last height.
    if (*static_cast<const std::uintptr_t*>(body) != kCharacterBodyVtable)
    {
        return result;
    }
    auto* const bytes      = static_cast<std::uint8_t*>(body);
    auto* const controller = *reinterpret_cast<std::uint8_t**>(bytes + kBodyControllerOffset);
    auto&       lastHeight = *reinterpret_cast<float*>(bytes + kBodyLastHeightOffset);
    auto* const asked      = reinterpret_cast<const float*>(controller + kAskedPositionOffset);
    // The last height is current only for the player, whose body moves with collision.
    if (lastHeight != result[1])
    {
        return result;
    }
    float lift = result[1] - asked[1];
    // Against a wall, the ground is read at a point that the body never reaches.
    if (std::abs(result[0] - asked[0]) + std::abs(result[2] - asked[2]) > 0.001F)
    {
        lift = std::min(lift, gBodyHeight - gDrawnHeight);
    }
    gBodyHeight  = result[1];
    gDrawnHeight = result[1];
    if (lift <= 0.0F || lift >= kMaxBodyLift)
    {
        return result;
    }
    using Getter      = void*(__thiscall*)(void*);
    void* const actor = VirtualFunction<Getter>(controller, 0x70)(controller);
    void* const model = VirtualFunction<Getter>(actor, 0x12C)(actor);
    void* const worn  = model != nullptr ? VirtualFunction<Getter>(model, 0x40)(model) : nullptr;
    if (worn != nullptr)
    {
        // The client already moved the worn objects with the body.
        alignas(16) const float offset[4]{ 0.0F, -lift, 0.0F, 0.0F };
        reinterpret_cast<void(__thiscall*)(void*, const float*)>(kMoveWorn)(worn, offset);
    }
    result[1] -= lift;
    lastHeight   = result[1];
    gDrawnHeight = result[1];
    return result;
}

bool IsPlayer(void* actor)
{
    auto* const manager = *reinterpret_cast<std::uint8_t**>(static_cast<std::uint8_t*>(actor) + kActorManagerOffset);
    return manager != nullptr && *reinterpret_cast<void**>(manager + kManagerPlayerOffset) == actor;
}

void __fastcall HookedGroundStep(void* actor, void*, float* position)
{
    // From the drawn height, the client would refuse steps that the body has climbed.
    if (position[1] == gDrawnHeight)
    {
        alignas(16) float current[4];
        VirtualFunction<float*(__thiscall*)(void*, float*)>(actor, 0x88)(actor, current);
        void* const node = *reinterpret_cast<void**>(static_cast<std::uint8_t*>(actor) + kActorNodeOffset);
        current[1]       = gBodyHeight;
        position[1]      = gBodyHeight;
        VirtualFunction<void(__thiscall*)(void*, const float*)>(node, 0x3C)(node, current);
    }
    gOriginalGroundStep(actor, position);
    if (IsPlayer(actor))
    {
        UpdateSprint(actor);
        UpdateLegs(actor);
    }
}

} // namespace

void InstallGround()
{
    const std::array hooks{
        // FUN_00A61130: reads the collision body's position, which replaces the ground
        // position its controller asked for. Down steep slopes the body lags more than 1 above it.
        GameHook{ 0x00A61130, { 0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x8B, 0x49, 0x2C, 0x83, 0xEC, 0x10 }, reinterpret_cast<void*>(&HookedBodyPosition), reinterpret_cast<void**>(&gOriginalBodyPosition) },
        // FUN_00660D80: picks the player's next ground height from the current one.
        GameHook{ 0x00660D80, { 0x55, 0x8B, 0xEC, 0x83, 0xE4, 0xF0, 0x81, 0xEC, 0x94, 0x00, 0x00, 0x00 }, reinterpret_cast<void*>(&HookedGroundStep), reinterpret_cast<void**>(&gOriginalGroundStep) },
    };
    if (MatchesSignature(kMoveWorn, kMoveWornSignature))
    {
        InstallGameHooks(hooks);
    }
}
