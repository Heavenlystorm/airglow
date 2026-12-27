// Header-only transport and thread-free RGB base. No system HID API is linked.
#pragma once
#include <algorithm>
#include <array>
#include <cstdlib>
#include <cstring>
#include <functional>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>
#include <unordered_map>
#include <vector>
#include "RGBControllerInterface.h"

inline void require(bool ok, const char* message) {
    if (!ok) throw std::runtime_error(message);
}

struct RGBController {
    virtual ~RGBController() = default;
    std::string name, vendor, description, location, serial;
    int type = 0;
    unsigned active_mode = 0;
    std::vector<mode> modes;
    std::vector<zone> zones;
    std::vector<led> leds;
    std::vector<RGBColor> colors;
    void SetupColors() { colors.resize(leds.size()); }
    void Shutdown() {}
    static std::string DeviceTypeToString(int) { return "fixture"; }
};

using DetectedControllers = std::vector<RGBController*>;
namespace StringUtils {
    std::string wstring_to_string(const std::wstring& s) { return {s.begin(), s.end()}; }
}
struct hidapi_wrapper {};
struct hid_device_info {
    int vendor_id = 0x1532, product_id = 0x0574, interface_number = 0;
    int usage_page = 0x59, usage = 1, bus_type = 1;
    const char* path = "fixture://lamps";
};

constexpr int HID_API_MAX_REPORT_DESCRIPTOR_SIZE = 4096;
using Bytes = std::vector<unsigned char>;
enum class Case { normal, no_device, no_descriptor, zero_id, no_attributes, zero_count,
                  short_attributes, no_positions, direct_close, failed_color };

struct hid_device {
    Case scenario;
    unsigned opens = 0, closes = 0, array_reads = 0, lamps = 0, serial_reads = 0;
    std::vector<Bytes> writes;
};
static hid_device* fixture = nullptr;

hid_device* hid_open_path(const char* path) {
    require(fixture && !std::strcmp(path, "fixture://lamps") && !fixture->opens, "unexpected open");
    ++fixture->opens;
    return fixture->scenario == Case::no_device ? nullptr : fixture;
}
void hid_close(hid_device* d) {
    require(d == fixture && !d->closes, "unexpected close");
    ++d->closes;
}

int hid_get_product_string(hid_device*, wchar_t* dst, size_t n) {
    require(n >= 8, "product buffer");
    std::copy_n(L"Fixture", 8, dst);
    return 0;
}
int hid_get_manufacturer_string(hid_device*, wchar_t*, size_t) { return -1; }
int hid_get_serial_number_string(hid_device* d, wchar_t*, size_t) {
    ++d->serial_reads;
    return -1; // no serial data in the fixture
}

int hid_get_report_descriptor(hid_device* d, unsigned char* dst, size_t size) {
    if (d->scenario == Case::no_descriptor) return -1;
    // Synthetic collections. Owner-reported usages, report IDs and sizes.
    Bytes desc = {0x05, 0x59, 0x09, 1, 0xa1, 1, 0x75, 8};
    constexpr unsigned char usages[] = {2, 0x20, 0x22, 0x50, 0x60, 0x70};
    constexpr unsigned char lengths[] = {23, 3, 29, 51, 10, 2};
    for (unsigned char i = 0; i < 6; ++i) {
        unsigned char id = 0x31 + i;
        // An explicit zero initializes the missing-ID branch deterministically.
        // Omitting an item entirely would read uninitialized upstream storage.
        if (d->scenario == Case::zero_id && i == 4) id = 0;
        desc.insert(desc.end(), {9, usages[i], 0xa1, 2, 0x85, id, 0x95,
                                 static_cast<unsigned char>(lengths[i] - 1), 0xb1, 2, 0xc0});
    }
    desc.push_back(0xc0);
    require(desc.size() <= size, "descriptor buffer");
    std::copy(desc.begin(), desc.end(), dst);
    return static_cast<int>(desc.size());
}

int hid_get_feature_report(hid_device* d, unsigned char* buf, size_t n) {
    require(d == fixture && n, "unexpected feature read");
    if (buf[0] == 0x31) {
        require(n == 23 && !d->array_reads && d->writes.empty(), "array read order");
        ++d->array_reads;
        if (d->scenario == Case::no_attributes) return -1;
        // OpenRazer #2704, comment 5208996279. Count 6, 10000 um per axis,
        // headset kind 11 and 20000 us minimum update interval.
        constexpr unsigned char attributes[23] = {
            0x31, 6, 0, 0x10, 0x27, 0, 0, 0x10, 0x27, 0, 0, 0x10, 0x27, 0, 0,
            11, 0, 0, 0, 0x20, 0x4e, 0, 0};
        const int length = d->scenario == Case::short_attributes ? 3 : 23;
        std::copy_n(attributes, length, buf);
        if (d->scenario == Case::zero_count) buf[1] = buf[2] = 0;
        return length;
    }
    require(buf[0] == 0x33 && n == 65 && d->lamps < 6 && d->writes.size() == 1,
            "unexpected per-lamp read");
    const unsigned i = d->lamps++;
    if (d->scenario == Case::no_positions) return -1;
    buf[1] = i;
    buf[3] = i * 10; // invented coordinates, no claim of physical geometry
    std::fill_n(buf + 23, 4, 255);
    buf[27] = 1;
    return 29; // the original driver requests a larger buffer
}

int hid_send_feature_report(hid_device* d, const unsigned char* data, size_t n) {
    require(d == fixture && d->writes.size() < 5 && n, "unexpected feature write");
    const Bytes b(data, data + n);
    if (d->writes.empty()) {
        require(d->array_reads == 1 && b == Bytes{0x32, 0, 0}, "query must select lamp zero");
    } else {
        require(d->lamps == 6 && (b == Bytes{0x36, 0} || b == Bytes{0x36, 1} ||
                (n == 51 && b[0] == 0x34)), "unexpected mode, range or lighting report");
    }
    d->writes.push_back(b);
    return d->scenario == Case::failed_color && data[0] == 0x34 ? -1 : static_cast<int>(n);
}
