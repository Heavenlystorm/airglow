// Compile the pinned detector, HID controller, layout corrections, RGB wrapper
// and HSV conversion verbatim against mocks. No hardware library is linked.
#include "mocks.hpp"
#include "QMKKeychronController_Devices.cpp"
#include "QMKKeychronController.cpp"
#include "RGBController_QMKKeychron.cpp"
#include "QMKKeychronControllerDetect.cpp"

struct Sample {
    int pid;
    unsigned count;
    bool patched;
};

static const Sample examples[] = {
#include "examples.inc"
};

static void positive(HIDDeviceDetectorBlock& detector, Sample sample, Response kind) {
    hid_device_info descriptor{0x3434, sample.pid, 2, 0xff60, 0x61, 1};
    require(detector.compare(&descriptor), "expected VID and Raw HID usage");
    for (auto member : {&hid_device_info::vendor_id, &hid_device_info::usage_page,
                        &hid_device_info::usage}) {
        auto wrong = descriptor;
        wrong.*member ^= 1;
        require(!detector.compare(&wrong), "descriptor filter too wide");
    }

    const keychron_patch* patch = nullptr;
    for (unsigned i = 0; i < KEYCHRON_PATCH_COUNT; ++i) {
        if (keychron_patches[i]->pid != sample.pid) continue;
        require(!patch, "duplicate layout correction");
        patch = keychron_patches[i];
    }
    require(sample.patched == (patch != nullptr), "compiled correction table mismatch");

    // Keep a single marked position for a correction and fill otherwise
    // disjoint synthetic rows. These coordinates do not depict a real board.
    hid_device fake{kind, {}};
    // The vendor LED tables for these three variants include one index with
    // no corresponding key. It still belongs in the complete lighting frame.
    if (sample.pid == 0x0311 || sample.pid == 0x0321) fake.unmapped = 14;
    if (sample.pid == 0x0351) fake.unmapped = 16;
    unsigned row = 0, col = 0;
    if (patch) {
        require(patch->num_entries > 0, "missing layout correction");
        const auto& first = patch->patch[0];
        row = first.row;
        col = first.col;
        fake.coordinates.emplace_back(first.source_row, first.source_col);
    } else {
        fake.coordinates.emplace_back(0, 0);
    }
    for (unsigned i = 1; i < sample.count; ++i)
        fake.coordinates.emplace_back(20 + i / 20, i % 20);

    fixture = &fake;
    auto detected = detector.function(&descriptor, detector.name);
    require(detected.size() == 1, "failed extension handshake");
    std::unique_ptr<RGBController> handle(detected.front());
    auto* rgb = dynamic_cast<RGBController_QMKKeychron*>(handle.get());
    require(rgb && rgb->description == "QMK Keychron Device" && rgb->type == DEVICE_TYPE_KEYBOARD,
            "wrong controller type");
    require(fake.opens == 1 && fake.versions == 1 && fake.capabilities == 1 &&
            fake.rows == 32 && fake.labels + (fake.unmapped < sample.count) == sample.count,
            "unexpected initialization");
    require(!fake.mode && !fake.palette && !fake.frames, "initialization changed lighting");
    require(rgb->zones.size() == 1 && rgb->zones[0].leds_count == sample.count &&
            rgb->colors.size() == sample.count && rgb->leds.size() == sample.count,
            "wrong runtime LED count");
    auto& matrix = rgb->zones[0].matrix_map;
    require(row < matrix.height && col < matrix.width &&
            matrix.map.at(row * matrix.width + col) == 0, "matrix correction not applied");
    require(rgb->modes.at(0).name == "Direct" && rgb->modes[0].value == 0xffff &&
            !(rgb->modes[0].flags & MODE_FLAG_MANUAL_SAVE), "unsafe direct-mode selection");
    rgb->active_mode = 0;
    rgb->DeviceUpdateMode();
    for (unsigned i = 0; i < sample.count; ++i)
        rgb->colors[i] = (255u - i) << ((i % 3) * 8);
    rgb->DeviceUpdateLEDs();
    require(fake.frames == (sample.count + 8) / 9 && fake.pixels == sample.count,
            "incomplete direct frame");
    handle.reset();
    require(fake.closes == 1, "unclosed fake handle");
    fixture = nullptr;
    if (kind == Response::supported)
        std::cout << sample.pid << ' ' << sample.count << ' ' << fake.frames << ' '
                  << sample.patched << '\n';
}

static void negative(HIDDeviceDetectorBlock& detector, Response kind) {
    hid_device_info descriptor{0x3434, examples[0].pid, 2, 0xff60, 0x61, 1};
    hid_device fake{kind, {}};
    fixture = &fake;
    require(detector.function(&descriptor, detector.name).empty(), "accepted unsupported firmware");
    require(fake.opens == 2 && fake.closes == fake.opens && !fake.rows && !fake.labels &&
            !fake.frames && !fake.mode && !fake.palette, "unsupported firmware received output");
    fixture = nullptr;
}

int main() {
    try {
        const char* offline = std::getenv("AIRGLOW_NO_HARDWARE");
        require(offline && !std::strcmp(offline, "1"), "set AIRGLOW_NO_HARDWARE=1");
        auto& blocks = DetectionManager::get()->hid_specific_detectors;
        require(blocks.size() == 1, "expected exactly one compiled detector");
        auto& detector = blocks.front();
        require(detector.name == "Keychron RGB QMK/ZMK Keyboard" &&
                detector.enabled_by_default && detector.vid == 0x3434 &&
                detector.pid == HID_PID_ANY && detector.interface == HID_INTERFACE_ANY &&
                detector.usage_page == 0xff60 && detector.usage == 0x61 &&
                detector.bus == HID_BUS_ANY, "keychron registration changed");
        for (auto sample : examples) positive(detector, sample, Response::supported);
        positive(detector, examples[0], Response::flag_only);
        positive(detector, examples[0], Response::version_only);
        negative(detector, Response::via_only);
        negative(detector, Response::wrong_reply);
        negative(detector, Response::no_reply);
        return 0;
    } catch (const std::exception& e) {
        std::cerr << "Keychron fixture failed: " << e.what() << '\n';
        return 1;
    }
}
