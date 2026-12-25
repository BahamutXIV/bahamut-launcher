#pragma once

#include <array>
#include <cstddef>
#include <cstdint>

// A character's bones, through the virtual functions of the client's pose object.

template <typename Function>
Function VirtualFunction(void* object, std::size_t offset)
{
    return reinterpret_cast<Function>((*static_cast<void***>(object))[offset / sizeof(void*)]);
}

struct alignas(16) Bone
{
    float m[4][4];
};

inline float Dot(const float* a, const float* b)
{
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

inline std::array<float, 3> Cross(const float* a, const float* b)
{
    return { a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0] };
}

inline int FindBone(void* pose, const char* name)
{
    return VirtualFunction<int(__thiscall*)(void*, const char*)>(pose, 0x0C)(pose, name);
}

inline int ParentBone(void* pose, int index)
{
    return VirtualFunction<int(__thiscall*)(void*, int)>(pose, 0x18)(pose, index);
}

inline Bone WorldBone(void* pose, int index)
{
    Bone bone;
    VirtualFunction<void*(__thiscall*)(void*, Bone*, int)>(pose, 0x1C)(pose, &bone, index);
    return bone;
}

inline Bone LocalBone(void* pose, int index)
{
    Bone bone;
    VirtualFunction<void*(__thiscall*)(void*, Bone*, int)>(pose, 0x28)(pose, &bone, index);
    return bone;
}

inline void SetLocalBone(void* pose, int index, const Bone& bone)
{
    alignas(16) const float position[4]{ bone.m[3][0], bone.m[3][1], bone.m[3][2], 1.0F };
    VirtualFunction<void(__thiscall*)(void*, int, const Bone*, const float*)>(pose, 0x2C)(pose, index, &bone, position);
}

// Gives a bone the direction of `world`, turned by the angle between two unit vectors.
inline void TurnBone(void* pose, int index, const Bone& world, const float* from, const float* to)
{
    const auto  turn   = Cross(from, to);
    const float same   = Dot(from, to);
    const Bone  parent = WorldBone(pose, ParentBone(pose, index));
    Bone        local  = LocalBone(pose, index);
    for (int i = 0; i < 3; ++i)
    {
        const float* const row   = world.m[i];
        const auto         side  = Cross(turn.data(), row);
        const float        along = Dot(turn.data(), row) / (1.0F + same);
        float              turned[3];
        for (int j = 0; j < 3; ++j)
        {
            turned[j] = row[j] * same + side[j] + turn[j] * along;
        }
        for (int j = 0; j < 3; ++j)
        {
            // Bones carry the character's size.
            local.m[i][j] = Dot(turned, parent.m[j]) / Dot(parent.m[j], parent.m[j]);
        }
    }
    SetLocalBone(pose, index, local);
}

// Moves the whole body up or down in the world.
inline void RaiseBody(void* pose, int body, float height)
{
    Bone       local = LocalBone(pose, body);
    const Bone root  = WorldBone(pose, ParentBone(pose, body));
    for (int i = 0; i < 3; ++i)
    {
        local.m[3][i] += height * root.m[i][1] / Dot(root.m[i], root.m[i]);
    }
    SetLocalBone(pose, body, local);
}

// The client's leg solver. Set before the first pose.
using LegSolverFunction            = void*(__cdecl*)(void*, const void*, void*);
inline LegSolverFunction gSolveLeg = nullptr;

// Bends a leg (thigh, shin and foot) so that its foot reaches a point.
inline void PlaceFoot(void* pose, const int (&bones)[3], float x, float y, float z)
{
    // The target, the knee's axis, and its lowest and highest angles.
    struct alignas(16)
    {
        int   bones[4];
        float target[4];
        float axis[4];
        float low;
        float high;
        float strength;
        float unused;
    } const request{ { bones[0], bones[1], bones[2] }, { x, y, z, 1.0F }, { 0.0F, 0.0F, 1.0F }, 0.0F, 180.0F, 1.0F };

    alignas(16) std::uint8_t result[0x40];
    gSolveLeg(result, &request, pose);
}
