// Standalone in-memory test doubles. No HID library or device enumeration.
#pragma once

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <functional>
#include <iostream>
#include <map>
#include <memory>
#include <mutex>
#include <set>
#include <string>
#include <thread>
#include <utility>
#include <vector>

#include "RGBControllerInterface.h"

inline void require(bool ok, const char* message)
{
    if(!ok)
    {
        std::fprintf(stderr, "HID++ mock failure: %s\n", message);
        std::exit(1);
    }
}

#define LOG_DEBUG(...)
#define LOG_INFO(...)
#define LOG_WARNING(...)
#define LOG_VERBOSE(...)
#define LOG_TRACE(...)
#define LOG_ERROR(...)

enum { LL_TRACE = 10 };

struct LogManager
{
    static LogManager* get()
    {
        static LogManager instance;
        return &instance;
    }
    int GetLogLevel() { return 0; }
};

struct RGBController
{
    virtual ~RGBController() = default;
    std::string name, vendor, description, location, serial, version;
    int type = 0;
    unsigned active_mode = 0;
    std::vector<mode> modes;
    std::vector<zone> zones;
    std::vector<led> leds;
    std::vector<RGBColor> colors;

    void SetupColors() { colors.resize(leds.size()); }
    void Shutdown() {}
};

class LogitechHIDPP20Controller;

struct LogitechHIDPP20ReceiverWatcher
{
    static void UnregisterSubDevice(LogitechHIDPP20Controller*) {}
};

struct Fixture
{
    uint16_t pid, zones, keys;
    bool keyboard;
};

struct Report
{
    std::array<uint8_t, 64> bytes{};
    size_t size = 20;
};

enum class Variant { Standard, Empty, Cards, Handshake, ExplicitShutdown, CombinedHandle,
                     Boot, ZeroTimers, IdleWake, Reconnect, Older8071, RejectStatic, Mouse8081 };

struct hid_device
{
    Fixture fixture;
    unsigned closes = 0;
    std::deque<Report> replies;
    std::vector<Report> writes;
    std::atomic<bool> painted{false};
    Variant variant = Variant::Standard;
    hid_device* primary = nullptr;
    bool split = false;
    bool can_paint = false;
    unsigned refused = 0;
    std::mutex wire;
    std::condition_variable changed;
    bool boot() const
    {
        return variant == Variant::Boot || variant == Variant::ZeroTimers
            || variant == Variant::IdleWake || variant == Variant::Reconnect;
    }
};

struct hid_device_info {};

inline void hid_close(hid_device* hid)
{
    ++hid->closes;
}

inline int hid_read_timeout(hid_device* hid, unsigned char* dst, size_t max, int timeout)
{
    std::unique_lock<std::mutex> guard(hid->wire);
    if(hid->boot() && timeout > 0)
        hid->changed.wait_for(guard, std::chrono::milliseconds(timeout), [&]{return !hid->replies.empty();});
    if(hid->replies.empty())
        return 0;
    auto reply = hid->replies.front();
    hid->replies.pop_front();
    require(reply.size <= max, "undersized read buffer");
    std::copy_n(reply.bytes.begin(), reply.size, dst);
    return static_cast<int>(reply.size);
}

int hid_write(hid_device* hid, const unsigned char* data, size_t n);
