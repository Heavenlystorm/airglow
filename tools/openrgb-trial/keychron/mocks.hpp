// An offline process boundary. Nothing here links HIDAPI, USB libraries, Qt,
// the OpenRGB event loop or system discovery. A fake owns exactly one handle.
#pragma once

#include <algorithm>
#include <array>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <cwchar>
#include <functional>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>
#include <vector>

#include "RGBControllerInterface.h"
#include "QMKKeycodes.h"

inline void require(bool ok, const char* message) {
    if (!ok) throw std::runtime_error(message);
}

// Use the upstream mode/zone/matrix types and real RGB adapter, replacing
// the generic threaded controller base with a single in-memory color buffer.
struct RGBController {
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

using DetectedControllers = std::vector<RGBController*>;
std::map<qmk_keycode, std::string> qmk_keynames{{4, "fixture"}};
namespace StringUtils {
std::string wstring_to_string(const std::wstring& value) {
    require(value == L"Fixture", "unexpected product string");
    return "Fixture";
}
}

struct hidapi_wrapper {};
struct hid_device_info {
    int vendor_id, product_id, interface_number, usage_page, usage, bus_type;
    const char* path = "fixture://keychron";
};

enum class Response { supported, via_only, flag_only, version_only, wrong_reply, no_reply };

struct hid_device {
    Response response;
    std::vector<std::pair<unsigned, unsigned>> coordinates;
    unsigned opens = 0, closes = 0, rows = 0, labels = 0, frames = 0, pixels = 0;
    unsigned versions = 0, capabilities = 0, palette = 0, mode = 0;
    unsigned unmapped = 255;
    bool pending = false;
    std::array<unsigned char, 32> command{};
};

static hid_device* fixture = nullptr;

hid_device* hid_open_path(const char* path) {
    require(fixture && std::strcmp(path, "fixture://keychron") == 0, "unexpected device path");
    require(fixture->opens == fixture->closes, "concurrent open");
    ++fixture->opens;
    return fixture;
}

void hid_close(hid_device* d) {
    require(d == fixture && d->opens == d->closes + 1 && !d->pending, "invalid close");
    ++d->closes;
}

int hid_get_product_string(hid_device*, wchar_t* dst, std::size_t n) {
    require(n >= 8, "product string");
    std::copy_n(L"Fixture", 8, dst);
    return 0;
}
int hid_get_manufacturer_string(hid_device*, wchar_t*, std::size_t) { return -1; }
int hid_get_serial_number_string(hid_device*, wchar_t*, std::size_t) { return -1; }

int hid_write(hid_device* d, const unsigned char* data, std::size_t n) {
    require(d == fixture && d->opens == d->closes + 1 && !d->pending, "unexpected write");
    require(n == 33 && data[0] == 0, "invalid HID frame");
    std::copy_n(data + 1, 32, d->command.begin());
    d->pending = true;
    return 33;
}


// Model just the fixed exchanges that the real controller is allowed to make.
// Unsupported firmware answers ordinary VIA but rejects the Keychron extension.
// No real key assignments, key presses or identifiers are available here.
int hid_read_timeout(hid_device* d, unsigned char* out, std::size_t n, int timeout) {
    require(d == fixture && d->pending && n == 32 && timeout > 0, "invalid response request");
    d->pending = false;
    const auto& q = d->command;
    std::fill_n(out, n, 0);
    out[0] = q[0];
    if (d->response == Response::no_reply) return 0;
    switch (q[0]) {
        case 0xb2:  // No wireless receiver is present.
            out[0] = 0xff;
            break;
        case 0x01:  // Ordinary VIA works even on our negative control.
            out[2] = 12;
            ++d->versions;
            break;
        case 0xa0:
            out[1] = 2;
            break;
        case 0xa1:
            std::memcpy(out + 1, "mock", 4);
            break;
        case 0xa2:
            ++d->capabilities;
            out[2] = (d->response == Response::supported || d->response == Response::flag_only)
                ? 0x81 : 0x01;
            break;
        case 0x04:
            {
                unsigned index = d->labels + (d->labels >= d->unmapped);
                require(q[1] == 0 && index < d->coordinates.size(), "unexpected label lookup");
                require(d->coordinates[index].first == q[2] &&
                        d->coordinates[index].second == q[3], "lookup outside synthetic layout");
            }
            ++d->labels;
            std::copy_n(q.begin(), 4, out);
            out[5] = 4;  // One fixed synthetic label for every LED.
            break;
        case 0x07:
            require(q[1] == 3 && q[2] == 2 && q[3] == 23 && !d->mode, "unexpected VIA change");
            ++d->mode;
            break;
        case 0xa8: {
            out[1] = q[1];
            switch (q[1]) {
                case 0x01:
                    if (d->response == Response::via_only) out[0] = 0xff;
                    if (d->response == Response::wrong_reply) out[1] = 0x99;
                    if (d->response != Response::flag_only) out[3] = 1;
                    break;
                case 0x05:
                    out[3] = static_cast<unsigned char>(d->coordinates.size());
                    break;
                case 0x06:
                    require(q[2] == d->rows++ && q[3] == 255 && q[4] == 255 && q[5] == 255,
                            "unexpected LED query");
                    std::fill(out + 3, out + n, 0xff);
                    for (unsigned i = 0; i < d->coordinates.size(); ++i) {
                        if (i == d->unmapped) continue;
                        auto [row, col] = d->coordinates[i];
                        require(col < 24 && row < 32, "invalid synthetic position");
                        if (row == q[2]) out[3 + col] = static_cast<unsigned char>(i);
                    }
                    break;
                case 0x08:
                    require(d->mode == 1 && q[2] == 0 && !d->palette, "expected solid palette");
                    ++d->palette;
                    break;
                case 0x0a: {
                    const unsigned total = static_cast<unsigned>(d->coordinates.size());
                    require(d->palette == 1 && d->pixels < total && q[2] == d->pixels &&
                            q[3] == std::min(9u, total - d->pixels), "wrong LED chunk");
                    for (unsigned j = 0; j < q[3]; ++j) {
                        // Pure red, green, blue at decreasing brightness.
                        unsigned i = d->pixels++;
                        require(q[4 + j * 3] == (i % 3) * 85 && q[5 + j * 3] == 255 &&
                                q[6 + j * 3] == 255 - i, "HSV conversion or ordering");
                    }
                    require(std::all_of(q.begin() + 4 + q[3] * 3, q.end(),
                                        [](auto v) { return !v; }), "nonzero frame padding");
                    ++d->frames;
                    break;
                }
                default:
                    throw std::runtime_error("unapproved Keychron command, including save");
            }
            break;
        }
        default:
            throw std::runtime_error("unapproved command, including VIA writes and save");
    }
    return 32;
}
