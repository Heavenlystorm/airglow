// Compare in-memory HID descriptors to the upstream registration blocks.
// No HID library, enumeration, controller constructors or output paths are linked.
#include <cstdlib>
#include <functional>
#include <iostream>
#include <stdexcept>
#include <string>
#include <vector>

struct hid_device_info {
    int vendor_id, product_id, interface_number, usage_page, usage, bus_type;
};
struct hidapi_wrapper {};
using DetectedControllers = std::vector<void*>;

DetectedControllers never_open(hid_device_info*, const std::string&) {
    std::abort();
}
DetectedControllers never_wrapped(hidapi_wrapper, hid_device_info*, const std::string&) {
    std::abort();
}

#include "registrations.inc"
#include "CorsairPeripheralV2Devices.h"
#ifdef TRIAL_SNAPSHOT
#include "NZXTHue2Devices.h"
#endif

static void verify(bool condition, const std::string& context) {
    if (!condition) throw std::runtime_error(context);
}

static void probe(BasicHIDBlock& block, bool wrapped) {
    verify(block.enabled_by_default && block.vid > 0 && block.pid > 0, block.name);
    const int fields[] = {block.vid, block.pid, block.interface, block.usage_page, block.usage, block.bus};
    int hid_device_info::* const members[] = {
        &hid_device_info::vendor_id, &hid_device_info::product_id,
        &hid_device_info::interface_number, &hid_device_info::usage_page,
        &hid_device_info::usage, &hid_device_info::bus_type,
    };
    hid_device_info info{};
    for (int i = 0; i < 6; ++i) info.*members[i] = fields[i] == -1 ? 1 : fields[i];
    verify(block.compare(&info) && block.matching_id(&info), block.name + " matching descriptor");
    for (int i = 0; i < 6; ++i) {
        auto wrong = info;
        wrong.*members[i] ^= 1;
        verify(block.compare(&wrong) == (fields[i] == -1), block.name + " field " + std::to_string(i));
        verify(block.matching_id(&wrong) == (i >= 2), block.name + " identity");
    }
    std::cout << "HID\t" << wrapped;
    for (int field : fields) std::cout << '\t' << field;
    std::cout << '\t' << trial_enabled(&block) << '\t' << block.name << '\n';
}

int main() try {
    auto& dm = *DetectionManager::get();
    verify(dm.hid_generic_detectors.empty() && dm.hid_wrapped_generic_detectors.empty(),
           "Unexpected wildcard ID");
    for (auto& block : dm.hid_specific_detectors) probe(block, false);
    for (auto& block : dm.hid_wrapped_specific_detectors) probe(block, true);

    // Data-only tables compiled directly from the archives, checked independently
    // of whether the detector name happens to appear in a source file.
    for (unsigned i = 0; i < CORSAIR_V2_DEVICE_COUNT; ++i) {
        const auto& d = *corsair_v2_device_list[i];
        if (d.pid == 0x1BB6 || d.pid == 0x1BD3 || d.pid == 0x1BC4) {
            verify(d.type == DEVICE_TYPE_KEYBOARD && d.zones[0], "Missing keyboard layout");
            std::cout << "CORSAIR\t" << d.pid << '\t' << int(d.rows) << '\t' << int(d.cols);
#ifdef TRIAL_SNAPSHOT
            std::cout << '\t' << d.pkt_size << '\t' << int(d.light_ctrl_reg);
#endif
            std::cout << '\n';
        }
    }
#ifdef TRIAL_SNAPSHOT
    for (unsigned i = 0; i < NZXT_HUE_2_NUM_DEVICES; ++i) {
        const auto& d = *nzxt_hue2_device_list[i];
        if (d.pid == 0x3014 || d.pid == 0x2011 || d.pid == 0x2019 || d.pid == 0x201F
            || d.pid == 0x2020 || d.pid == 0x2022) {
            verify(d.zones[0] != nullptr, "Missing NZXT lighting zone");
            if (d.pid == 0x3014)
                verify(d.protocol == NZXT_HUE_2_PROTOCOL_2024_PLUS, "Kraken Plus protocol");
            std::cout << "NZXT\t" << d.pid << '\t' << d.num_rgb_channels << '\t'
                      << d.num_fan_channels << '\t' << d.packet_size << '\t' << d.zones[0]->name << '\n';
        }
    }
#endif
    return 0;
} catch (const std::exception& e) {
    std::cerr << "Registration fixture failed: " << e.what() << '\n';
    return 1;
}
