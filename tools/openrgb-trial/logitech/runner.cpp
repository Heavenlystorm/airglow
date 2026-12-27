// The full original Logitech controller and RGB adapter are staged by check.py.
#include "mocks.hpp"
#include "RGBControllerKeyNames.cpp"
#include "LogitechHIDPP20Controller.cpp"
#include "RGBController_LogitechHIDPP20.cpp"
#include "KeyboardLayoutManager.cpp"

LogitechHIDPP20IdleSettings* LogitechHIDPP20IdleSettings::instance()
{
    static LogitechHIDPP20IdleSettings settings;
    return &settings;
}

void LogitechHIDPP20IdleSettings::load() {}

std::string LogitechHIDPP20Controller::GetCenturionSubDeviceName(const std::string&)
{
    require(false, "unexpected Centurion discovery");
    return "";
}

bool eligible(const HIDPP20DeviceCapabilities& caps)
{
    return
#include "gate.inc"
    ;
}

// Distinct page indices from IRoot, unrelated to USB product IDs. Unsupported
// pages (including profile management and key remapping) always return zero.
static constexpr uint8_t zone_idx = 4;
static constexpr uint8_t key_idx = 5;
static constexpr int simulated_keys = 17;

static int word(const uint8_t* bytes)
{
    return bytes[0] * 256 + bytes[1];
}

int hid_write(hid_device* hid, const unsigned char* data, size_t n)
{
    require((n == 7 && data[0] == 0x10) || (n == 20 && data[0] == 0x11)
            || (n == 64 && data[0] == 0x12), "report ID/length");
    require(data[1] == 0xff && (data[3] & 15) == 7, "unexpected recipient or software ID");
    bool on_secondary = hid->primary != nullptr;
    if(on_secondary) hid = hid->primary;
    std::lock_guard<std::mutex> guard(hid->wire);
    require(on_secondary == (hid->split && n == 64), "wrong HID collection");
    const auto f = hid->fixture;
    const bool empty = hid->variant == Variant::Empty;
    const bool reject = hid->variant == Variant::RejectStatic;
    const bool mouse = hid->variant == Variant::Mouse8081;
    const char* name = mouse || reject ? "G502 X PLUS" : "Fixture";
    Report request;
    request.size = n;
    std::copy_n(data, n, request.bytes.begin());
    hid->writes.push_back(request);
    const auto* q = request.bytes.data() + 4;
    int index = data[2], fn = data[3] & 0xf0;
    Report response;
    std::copy_n(data, 4, response.bytes.begin());
    response.bytes[0] = 0x11;
    auto* a = response.bytes.data() + 4;

    if(index == 0 && fn == 0)
    {
        int page = word(q);
        if(page == 1) a[0] = 1;
        else if(page == 3) a[0] = 2;
        else if(page == 5) a[0] = 3;
        else if(page == 0x4522 && hid->variant == Variant::Handshake) a[0] = 6;
        else if(page == 0x1d4b && hid->variant == Variant::Reconnect) a[0] = 7;
        else if(page && page == f.zones)
        {
            a[0] = zone_idx;
            a[2] = hid->variant == Variant::Older8071 ? 0 : (page == 0x8071 ? 4 : 7);
        }
        else if(page && page == f.keys) a[0] = key_idx;
    }
    else if(index == 2 && fn == 0)
    {
        a[9] = uint8_t(f.pid >> 8);
        a[10] = uint8_t(f.pid);
    }
    else if(index == 2 && fn == 0x20)
    {
        // No real serial numbers.
    }
    else if(index == 3 && fn == 0)
        a[0] = uint8_t(std::strlen(name));
    else if(index == 3 && fn == 0x10 && q[0] == 0)
        std::memcpy(a, name, std::strlen(name));
    else if(index == 3 && fn == 0x20)
        a[0] = f.keyboard ? 0 : 3;
    else if(index == zone_idx && f.zones == 0x8071 && fn == 0)
    {
        a[0] = q[0];
        a[1] = q[1];
        if(q[0] == 0xff && q[1] == 0xff)
            a[2] = empty ? 0 : (reject ? 1 : 2);
        else if(q[0] == 0xff && q[1] == 0 && hid->variant == Variant::Cards)
        {
            a[10] = 0xa2;
            a[11] = 0x35;
        }
        else if(q[0] == 0xff && q[1] == 0)
        {
            // No optional effect cards. Return the HID++ unsupported-argument error.
            response.bytes[2] = 0xff;
            response.bytes[3] = zone_idx;
            a[0] = data[3];
            a[1] = 0x02;
        }
        else
        {
            require(q[0] < 2 && (q[1] == 0xff || !q[1] || (reject && q[1] == 1)),
                    "unexpected cluster lookup");
            a[3] = (reject && !q[1]) ? 0 : 1;
            if(q[1] == 0xff) a[4] = reject ? 2 : 1;
        }
    }
    else if(index == zone_idx && f.zones == 0x8070 && fn <= 0x20)
    {
        if(fn == 0) a[0] = empty ? 0 : 1;
        else if(fn == 0x10) a[2] = a[3] = 1;
        else a[3] = 1;
    }
    else if(index == key_idx && f.keys == 0x8080 && fn <= 0x20)
    {
        if(fn == 0)
        {
            a[1] = a[4] = 1;
            a[6] = simulated_keys;
        }
        else if(fn == 0x10 && word(q) == 1)
            a[1] = simulated_keys;
        else
        {
            require(fn == 0x20 && word(q) == 1 && q[4] == 0, "unexpected 8080 read");
            int start = word(q + 2);
            require(start <= 28 && start % 14 == 0, "unexpected 8080 page");
            response.bytes[0] = 0x12;
            response.size = 64;
            std::copy_n(q, 4, a);
            for(int i = 0; !empty && i < 14 && start + i < simulated_keys; ++i)
                a[4 + i * 4] = uint8_t(4 + start + i);
        }
    }
    else if(index == key_idx && f.keys == 0x8081 && fn == 0)
    {
        require(!q[0] && q[1] <= 2 && !q[2], "unexpected 8081 bitmap page");
        a[1] = q[1];
        for(int i = mouse ? 1 : 4; !empty && q[1] == 0 && i < (mouse ? 9 : 4 + simulated_keys); ++i)
            a[2 + i / 8] |= uint8_t(1 << (i % 8));
        // Two set padding bits must not be interpreted as addressable positions.
        if(q[1] == 0) a[2] |= 1;
        if(q[1] == 2) a[15] |= 0x80;
    }
    else if(hid->boot() && index == zone_idx && fn == 0x70 && q[0] == 0)
    {
        if(hid->variant != Variant::ZeroTimers)
        {
            a[4] = 60;
            a[5] = 1;
            a[6] = 44;
        }
    }
    else if(hid->boot() && index == zone_idx && fn == 0x30 && !q[0] && !q[1] && q[2] == 0x20)
        std::copy_n(q, 3, a);  // read sleep-ramp settings
    else if(hid->variant == Variant::ZeroTimers && index == zone_idx && fn == 0x70 && q[0] == 1)
        std::copy_n(q, 16, a);
    else if(hid->can_paint && index == 6 && hid->variant == Variant::Handshake
            && (fn == 0x30 || fn == 0x10))
        require(std::all_of(q, q + 16, [](uint8_t v){return v == 0;}), "unexpected 4522 payload");
    else if(hid->can_paint && reject && index == zone_idx && fn == 0x10 && q[5] == 2)
    {
        response.bytes[2] = 0xff;
        response.bytes[3] = zone_idx;
        a[0] = data[3];
        a[1] = 0x05;  // NOT_ALLOWED
        ++hid->refused;
    }
    else if(hid->can_paint && index == zone_idx && f.zones == 0x8071
            && (fn == 0x10 || fn == 0x50 || fn == 0x70 || fn == 0x80))
        std::copy_n(q, 16, a);
    else if(hid->can_paint && index == zone_idx && f.zones == 0x8070
            && (fn == 0x30 || fn == 0x80))
        std::copy_n(q, 16, a);
    else if(hid->can_paint && index == key_idx && f.keys == 0x8080 && fn == 0x30)
    {
        require(n == 64, "8080 color frame size");
        return int(n);
    }
    else if(hid->can_paint && index == key_idx && f.keys == 0x8080 && fn == 0x50)
        hid->painted = true;
    else if(hid->can_paint && index == key_idx && f.keys == 0x8081 && fn == 0x10)
    {
        for(int i = 0; i < 4; ++i)
            a[i] = q[4 * i];
    }
    else if(hid->can_paint && hid->variant == Variant::IdleWake && index == key_idx && fn == 0x50)
    {
        for(int i = 0; i < 3; ++i)
        {
            const auto* part = q + 5 * i;
            require(!part[2] && !part[3] && !part[4], "unexpected wake color");
            a[i] = part[0];
        }
    }
    else if(hid->can_paint && hid->variant == Variant::IdleWake && index == key_idx && fn == 0x60)
    {
        require(!q[0] && !q[1] && !q[2], "unexpected wake spot color");
        a[3] = q[3];
    }
    else if(hid->can_paint && index == key_idx && f.keys == 0x8081 && fn == 0x70)
        hid->painted = true;
    else
    {
        std::fprintf(stderr, "%04X index %d fn %02X payload %02X %02X %02X\n",
                     f.pid, index, fn, q[0], q[1], q[2]);
        require(false, "unapproved command");
    }
    hid->replies.push_back(response);
    hid->changed.notify_all();
    return int(n);
}

// Check the reports delivered to the mock independently of its replies. A
// fixture LED can be a placeholder in the upstream keyboard layout, so compare
// each nonzero mapped LED's color and address, not just packet counts.
struct Output
{
    size_t positions = 0;
    size_t colors = 0;
    size_t packets = 0;
    size_t ram_primers = 0;
};

using Colors = std::multiset<std::pair<unsigned, unsigned>>;

static Output verify(const hid_device& hid, size_t cursor, size_t positions, const Colors& expected)
{
    const auto f = hid.fixture;
    Output out{positions};
    Colors seen;
    auto next = [&](int index, int function) {
        require(cursor < hid.writes.size(), "missing packet");
        const auto& packet = hid.writes[cursor++].bytes;
        require(packet[2] == index && packet[3] == (function | 7), "command sequence");
        return packet.data() + 4;
    };
    auto expect = [&](int index, int function, std::initializer_list<uint8_t> bytes) {
        auto q = next(index, function);
        require(std::equal(bytes.begin(), bytes.end(), q)
                && std::all_of(q + bytes.size(), q + 16, [](uint8_t v){return !v;}),
                "unexpected control payload");
    };
    auto observe = [&](unsigned id, const uint8_t* color) {
        seen.emplace(id, ToRGBColor(color[0], color[1], color[2]));
    };
    if(f.zones == 0x8071)
    {
        expect(zone_idx, 0x50, {1, 3, 6});
        if(hid.variant == Variant::Handshake)
        {
            expect(6, 0x30, {});
            expect(6, 0x10, {});
        }
        expect(zone_idx, 0x80, {1, 1});
        expect(zone_idx, 0x70, {1, 0, 0, 0, 60, 1, 44});
        if(f.keys)
        {
            for(unsigned i = 0; i < 2; ++i)
            {
                auto q = next(zone_idx, 0x10);
                const bool cards = hid.variant == Variant::Cards;
                require(q[0] == (cards ? 0xff : i) && q[1] == (cards ? 2 - i : 0)
                        && !q[2] && !q[3] && !q[4] && !q[5], "cluster primer");
                if(cards && !i) require(word(q + 8) == 0xa235, "effect card selection");
                // 8071 v4 table 9: bit 0 selects RAM, bit 1 selects EEPROM.
                // The same byte has a different meaning on the 8070 page.
                require(q[12] == 1, "unexpected 8071 primer flags");
                ++out.ram_primers;
            }
            if(hid.variant == Variant::Handshake)
            {
                expect(key_idx, 0x10, {4});
                expect(key_idx, 0x70, {});
            }
        }
    }
    else if(f.zones == 0x8070 && !f.keys)
        expect(zone_idx, 0x80, {1, 1});

    if(!f.keys)
    {
        for(size_t i = 0; i < positions; ++i)
        {
            auto q = next(zone_idx, f.zones == 0x8071 ? 0x10 : 0x30);
            require(q[0] == i && q[1] == (hid.variant == Variant::RejectStatic ? 1 : 0)
                    && q[5] == 2 && !q[12], "live static cluster");
            observe(q[0], q + 2);
            ++out.packets;
        }
    }
    else
    {
        bool legacy = f.keys == 0x8080;
        while(seen.size() < expected.size())
        {
            auto q = next(key_idx, legacy ? 0x30 : 0x10);
            int type = legacy ? word(q) : 0;
            int entries = legacy ? word(q + 2) : 4;
            if(legacy)
            {
                require(type && entries > 0 && entries <= 14, "8080 header");
                q += 4;
            }
            for(int i = 0; i < entries; ++i, q += 4)
            {
                if(!legacy && !q[0])
                {
                    require(!q[1] && !q[2] && !q[3], "nonzero 8081 padding");
                    continue;
                }
                observe((type << 8) | q[0], q + 1);
            }
            ++out.packets;
        }
        expect(key_idx, legacy ? 0x50 : 0x70, {});
    }
    if(f.zones == 0x8071)
        expect(zone_idx, 0x50, {1, 3, 5});
    if(hid.variant == Variant::ExplicitShutdown)
        expect(zone_idx, 0x50, {1, 0, 0});
    require(cursor == hid.writes.size(), "extra output during lighting or destruction");
    require(!seen.empty() && seen == expected, "mismatched RGB values or LED addresses");
    out.colors = seen.size();
    return out;
}

static Output trial(Fixture fixture, bool expected_probe, bool expected_gate,
                    Variant variant = Variant::Standard)
{
    hid_device hid{fixture};
    hid_device vl{fixture};
    vl.primary = &hid;
    hid.variant = variant;
    hid.split = fixture.keys == 0x8080 && variant != Variant::CombinedHandle;
    auto controller = std::make_unique<LogitechHIDPP20Controller>(
        &hid, "mock://fixture", 0xff, false, nullptr, hid.split ? 0xff43 : 0xff00,
        hid.split ? &vl : &hid, false);
    auto check_handles = [&] {
        require(hid.closes == 1 && vl.closes == unsigned(hid.split), "HID handle lifetime");
        require(hid.replies.empty(), "unconsumed response");
    };
    bool probed = controller->Probe();
    const auto& caps = controller->GetCapabilities();
    require(caps.pid_wired == fixture.pid, "missing product identity");
    require(probed == expected_probe && eligible(caps) == expected_gate, "feature eligibility");
    if(fixture.keys && variant != Variant::Empty)
    {
        if(fixture.keys == 0x8080)
            require(caps.has_perkey_8080 && caps.perkey_8080_types.size() == 1
                    && caps.perkey_8080_types[0].key_ids.size() == simulated_keys, "8080 discovery");
        else
            require(caps.has_perkey && caps.perkey_zone_ids.size()
                    == (variant == Variant::Mouse8081 ? 8 : simulated_keys),
                    "8081 discovery or padding");
    }
    if(!probed || !eligible(caps))
    {
        controller.reset();
        check_handles();
        return {};
    }
    controller->Initialize();
    auto* driver = controller.get();
    bool detached = false;
    auto rgb = std::make_unique<RGBController_LogitechHIDPP20>(controller.release(), [&]{detached = true;});
    require(!rgb->modes.empty() && rgb->modes[0].name == "Direct", "missing Direct mode");
    size_t positions = rgb->colors.size();
    require(positions && positions == rgb->leds.size() && positions < 192, "simulated LED count");
    Colors expected;
    for(size_t i = 0; i < positions; ++i)
    {
        rgb->colors[i] = ToRGBColor(0x40 + i, 0x56, 0x78);
        unsigned id = rgb->leds[i].value;
        if(!fixture.keys || id)
            expected.emplace(id, rgb->colors[i]);
    }
    size_t first = hid.writes.size();
    if(fixture.zones == 0x8070)
        require(!caps.has_power_mgmt && !caps.idx_wireless_status, "unexpected legacy watcher");
    hid.can_paint = true;
    rgb->DeviceUpdateLEDs();
    if(fixture.keys)
    {
        auto until = std::chrono::steady_clock::now() + std::chrono::seconds(2);
        while(!hid.painted && std::chrono::steady_clock::now() < until)
            std::this_thread::sleep_for(std::chrono::milliseconds(1));
        require(hid.painted, "no frame commit");
        // Wait for the sender's full frame transaction before destroying it.
        std::lock_guard<std::recursive_mutex> guard(driver->TransactionMutex());
    }
    if(variant == Variant::ExplicitShutdown)
        driver->Shutdown();
    rgb.reset();
    require(detached, "adapter cleanup callback");
    require(hid.refused == unsigned(variant == Variant::RejectStatic), "expected mock refusal");
    check_handles();
    return verify(hid, first, positions, expected);
}

// Exercise the real driver's autonomous activity callback separately from
// the explicit SDK-style updates. All traffic stays inside the fake queue.
static void boot(Variant variant)
{
    hid_device hid{{0xc351, 0x8071, 0x8081, true}};
    hid.variant = variant;
    auto controller = std::make_unique<LogitechHIDPP20Controller>(
        &hid, "mock://fixture", 0xff, false, nullptr, 0xff00, &hid, false);
    require(controller->Probe() && eligible(controller->GetCapabilities())
            && controller->GetCapabilities().has_power_mgmt, "power manager fixture");
    controller->Initialize();
    auto* driver = controller.get();
    auto rgb = std::make_unique<RGBController_LogitechHIDPP20>(controller.release(), []{});
    const size_t start = hid.writes.size();
    driver->StartPowerManager();
    const size_t after_startup = hid.writes.size();
    unsigned timer_reads = 0, timer_sets = 0, ramp_reads = 0;
    for(size_t i = start; i < after_startup; ++i)
    {
        const auto& b = hid.writes[i].bytes;
        if(b[2] == 0) continue;
        require(b[2] == zone_idx, "unexpected startup feature");
        if(b[3] == 0x77 && !b[4]) ++timer_reads;
        else if(b[3] == 0x77 && b[4] == 1 && word(&b[7]) == 60 && word(&b[9]) == 300)
            ++timer_sets;
        else if(b[3] == 0x37 && !b[4] && !b[5] && b[6] == 0x20) ++ramp_reads;
        else require(false, "unexpected startup command");
    }
    require(timer_reads == 1 && ramp_reads == 1
            && timer_sets == unsigned(variant == Variant::ZeroTimers), "startup timer behavior");
    if(variant == Variant::IdleWake)
    {
        auto event = [&](uint8_t state) {
            Report e;
            e.bytes = {0x11, 0xff, zone_idx, 0x10, state};
            std::unique_lock<std::mutex> guard(hid.wire);
            hid.can_paint = true;
            hid.replies.push_back(e);
            hid.changed.notify_all();
            bool done = hid.changed.wait_for(guard, std::chrono::seconds(2), [&]{
                return state ? hid.painted.load() : hid.writes.size() > after_startup;
            });
            require(done, "no response to simulated idle/wake");
        };
        event(0);
        event(1);
        std::lock_guard<std::recursive_mutex> guard(driver->TransactionMutex());
    }
    rgb.reset();
    require(hid.closes == 1 && hid.replies.empty(), "autonomous shutdown");
    if(variant == Variant::IdleWake)
    {
        const auto& first = hid.writes[after_startup].bytes;
        require(first[2] == zone_idx && first[3] == 0x57 && first[4] == 1 && first[5] == 3 && first[6] == 3,
                "idle control claim");
        unsigned primers = 0;
        for(size_t i = after_startup; i < hid.writes.size(); ++i)
        {
            const auto& b = hid.writes[i].bytes;
            if(b[2] == zone_idx && b[3] == 0x17 && b[16] == 1) ++primers;
        }
        require(primers == 2, "autonomous wake primer");
    }
    else
        require(hid.writes.size() == after_startup, "unexpected traffic before first paint");
}

// A deliberately generic, synthetic keyboard. There is no claim that any
// reviewed wired product actually exposes the optional wireless-status page.
static void reconnect()
{
    hid_device hid{{0xeeee, 0x8070, 0x8080, true}};
    hid.variant = Variant::Reconnect;
    auto controller = std::make_unique<LogitechHIDPP20Controller>(
        &hid, "mock://fixture", 0xff, false, nullptr, 0xff43, &hid, false);
    const auto& caps = controller->GetCapabilities();
    require(controller->Probe() && eligible(caps) && !caps.has_power_mgmt
            && caps.idx_wireless_status == 7, "event watcher fixture");
    controller->Initialize();
    auto* driver = controller.get();
    auto rgb = std::make_unique<RGBController_LogitechHIDPP20>(controller.release(), []{});
    const size_t start = hid.writes.size();
    driver->StartPowerManager();
    driver->StartEventWatcher();
    {
        std::unique_lock<std::mutex> guard(hid.wire);
        require(hid.writes.size() == start, "implicit 8070 write during startup");
        hid.can_paint = true;
        Report e;
        e.bytes = {0x11, 0xff, 7, 0, 1, 1};
        hid.replies.push_back(e);
        hid.changed.notify_all();
        bool done = hid.changed.wait_for(guard, std::chrono::seconds(2), [&]{return hid.painted.load();});
        require(done, "no response to simulated reconnect");
    }
    {
        std::lock_guard<std::recursive_mutex> guard(driver->TransactionMutex());
    }
    rgb.reset();
    require(hid.closes == 1 && hid.replies.empty(), "event watcher shutdown");
    require(hid.writes.size() > start + 1 && hid.writes[start].bytes[3] == 0x37
            && hid.writes.back().bytes[3] == 0x57, "missing 8080 reconnect frame");
}

int main()
{
    Fixture fixtures[] = {
#include "examples.inc"
    };
    for(auto fixture : fixtures)
    {
        auto result = trial(fixture, true, true);
        std::cout << fixture.pid << ' ' << result.positions << ' ' << result.colors << ' '
                  << result.packets << ' ' << result.ram_primers << '\n';
        trial({fixture.pid, 0, 0, fixture.keyboard}, false, false);
        trial(fixture, false, false, Variant::Empty);
        if(fixture.keys == 0x8080)
            trial({fixture.pid, 0, 0x8080, true}, true, false);
    }
    trial({0xc331, 0x8070, 0, true}, true, true);
    trial({0xc351, 0, 0x8081, true}, true, true);
    trial({0xc331, 0x8070, 0x8080, true}, true, true, Variant::CombinedHandle);
    trial({0xc351, 0x8071, 0x8081, true}, true, true, Variant::Handshake);
    trial({0xc351, 0x8071, 0x8081, true}, true, true, Variant::Cards);
    trial({0xc095, 0x8071, 0, false}, true, true, Variant::ExplicitShutdown);
    trial({0xc351, 0x8071, 0x8081, true}, true, true, Variant::Older8071);
    trial({0xc095, 0x8071, 0, false}, true, true, Variant::RejectStatic);
    trial({0xc095, 0x8071, 0x8081, false}, true, true, Variant::Mouse8081);
    boot(Variant::Boot);
    boot(Variant::ZeroTimers);
    boot(Variant::IdleWake);
    reconnect();
    return 0;
}
