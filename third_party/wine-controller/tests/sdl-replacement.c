// Process-local SDL virtual controllers for the Wine hot-plug regression.
// Linux x86_64 only. Creates no OS input devices or windows.
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <SDL.h>
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
static void*         real;
static Uint64        started;
static int           phase = -1;
static SDL_Joystick* pads[2];

static Uint64 tick(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000ULL + t.tv_nsec / 1000000;
}

#define FUNC(type, name) ((type)dlsym(real, #name))

static void attach(int slot, int model)
{
    SDL_VirtualJoystickDesc d = { 0 };
    d.version                 = SDL_VIRTUAL_JOYSTICK_DESC_VERSION;
    d.type                    = SDL_JOYSTICK_TYPE_GAMECONTROLLER;
    d.naxes                   = 6;
    d.nbuttons                = 15;
    d.nhats                   = 1;
    d.vendor_id               = 0xbeef;
    d.product_id              = 0xb001 + model;
    d.name                    = "Bahamut replacement fixture";
    int index                 = FUNC(int (*)(const SDL_VirtualJoystickDesc*), SDL_JoystickAttachVirtualEx)(&d);
    pads[slot]                = FUNC(SDL_Joystick * (*)(int), SDL_JoystickOpen)(index);
    if (pads[slot])
        for (int axis = 4; axis < 6; axis++)
            FUNC(int (*)(SDL_Joystick*, int, Sint16), SDL_JoystickSetVirtualAxis)(pads[slot], axis, -32768);
    fprintf(stderr, "BAHAMUT_FIXTURE attach slot=%d model=%d id=%d tick=%llu\n", slot, model, FUNC(SDL_JoystickID (*)(SDL_Joystick*), SDL_JoystickInstanceID)(pads[slot]), (unsigned long long)tick());
}

static void detach(int slot)
{
    if (!pads[slot])
        return;
    SDL_JoystickID id    = FUNC(SDL_JoystickID (*)(SDL_Joystick*), SDL_JoystickInstanceID)(pads[slot]);
    int            count = FUNC(int (*)(void), SDL_NumJoysticks)();
    for (int i = 0; i < count; i++)
        if (FUNC(SDL_JoystickID (*)(int), SDL_JoystickGetDeviceInstanceID)(i) == id)
        {
            FUNC(int (*)(int), SDL_JoystickDetachVirtual)(i);
            break;
        }
    FUNC(void (*)(SDL_Joystick*), SDL_JoystickClose)(pads[slot]);
    pads[slot] = NULL;
    fprintf(stderr, "BAHAMUT_FIXTURE detach slot=%d id=%d tick=%llu\n", slot, id, (unsigned long long)tick());
}

static void advance(void)
{
    int sec = (tick() - started) / 1000;
    if (sec == phase)
        return;
    phase = sec;
    if (sec == 0)
    {
        attach(0, 0);
        attach(1, 1);
    }
    if (sec == 5)
        detach(0);
    if (sec == 7)
    {
        detach(1);
        attach(0, 1);
    }
    if (sec == 13)
        detach(0);
    if (sec == 15)
        attach(0, 2);
    if (sec == 16)
        attach(1, 1);
    if (sec == 22)
    {
        detach(0);
        detach(1);
    }
    if (pads[0])
    {
        FUNC(int (*)(SDL_Joystick*, int, Uint8), SDL_JoystickSetVirtualButton)(pads[0], 0, sec == 2);
        FUNC(int (*)(SDL_Joystick*, int, Uint8), SDL_JoystickSetVirtualButton)(pads[0], 1, sec == 9);
        FUNC(int (*)(SDL_Joystick*, int, Uint8), SDL_JoystickSetVirtualButton)(pads[0], SDL_CONTROLLER_BUTTON_DPAD_DOWN, sec == 18);
    }
}

int SDL_Init(Uint32 flags)
{
    int result = FUNC(int (*)(Uint32), SDL_Init)(flags);
    if (!result)
    {
        started = tick();
        advance();
    }
    return result;
}

int SDL_WaitEventTimeout(SDL_Event* e, int timeout)
{
    advance();
    return FUNC(int (*)(SDL_Event*, int), SDL_WaitEventTimeout)(e, timeout);
}

// Forward Wine's SDL imports without changing their calling convention.
#define FOR_EACH_IMPORT(X)           \
    X(SDL_GameControllerAddMapping)  \
    X(SDL_GameControllerClose)       \
    X(SDL_GameControllerEventState)  \
    X(SDL_GameControllerGetAxis)     \
    X(SDL_GameControllerGetButton)   \
    X(SDL_GameControllerName)        \
    X(SDL_GameControllerOpen)        \
    X(SDL_GetError)                  \
    X(SDL_GetTicks)                  \
    X(SDL_HapticClose)               \
    X(SDL_HapticDestroyEffect)       \
    X(SDL_HapticGetEffectStatus)     \
    X(SDL_HapticNewEffect)           \
    X(SDL_HapticNumAxes)             \
    X(SDL_HapticOpenFromJoystick)    \
    X(SDL_HapticPause)               \
    X(SDL_HapticQuery)               \
    X(SDL_HapticRumbleInit)          \
    X(SDL_HapticRumblePlay)          \
    X(SDL_HapticRumbleStop)          \
    X(SDL_HapticRumbleSupported)     \
    X(SDL_HapticRunEffect)           \
    X(SDL_HapticSetAutocenter)       \
    X(SDL_HapticSetGain)             \
    X(SDL_HapticStopAll)             \
    X(SDL_HapticStopEffect)          \
    X(SDL_HapticUnpause)             \
    X(SDL_HapticUpdateEffect)        \
    X(SDL_IsGameController)          \
    X(SDL_JoystickClose)             \
    X(SDL_JoystickEventState)        \
    X(SDL_JoystickGetAxis)           \
    X(SDL_JoystickGetGUID)           \
    X(SDL_JoystickGetGUIDString)     \
    X(SDL_JoystickGetHat)            \
    X(SDL_JoystickGetProduct)        \
    X(SDL_JoystickGetProductVersion) \
    X(SDL_JoystickGetSerial)         \
    X(SDL_JoystickGetType)           \
    X(SDL_JoystickGetVendor)         \
    X(SDL_JoystickInstanceID)        \
    X(SDL_JoystickIsHaptic)          \
    X(SDL_JoystickName)              \
    X(SDL_JoystickNumAxes)           \
    X(SDL_JoystickNumBalls)          \
    X(SDL_JoystickNumButtons)        \
    X(SDL_JoystickNumHats)           \
    X(SDL_JoystickOpen)              \
    X(SDL_JoystickRumble)            \
    X(SDL_JoystickRumbleTriggers)    \
    X(SDL_PushEvent)                 \
    X(SDL_RegisterEvents)            \
    X(SDL_SetHint)
#define FORWARD(name)                                         \
    __attribute__((visibility("hidden"))) void* proxy_##name; \
    __asm__(".pushsection .text\n.globl " #name "\n.type " #name ",@function\n" #name ": jmp *proxy_" #name "(%rip)\n.popsection\n");
FOR_EACH_IMPORT(FORWARD)

__attribute__((constructor)) static void initialize(void)
{
    const char* library = getenv("BAHAMUT_TEST_SDL_LIBRARY");
    real                = library ? dlopen(library, RTLD_NOW | RTLD_LOCAL | RTLD_DEEPBIND) : NULL;
    if (!real)
    {
        fprintf(stderr, "Cannot load test SDL library: %s\n", dlerror());
        _exit(1);
    }
#define RESOLVE(name)                                       \
    proxy_##name = dlsym(real, #name);                      \
    if (!proxy_##name)                                      \
    {                                                       \
        fprintf(stderr, "Missing SDL import: %s\n", #name); \
        _exit(1);                                           \
    }
    FOR_EACH_IMPORT(RESOLVE)
}
