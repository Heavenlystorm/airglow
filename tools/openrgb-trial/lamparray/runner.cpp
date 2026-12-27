// Compile the original callback, driver and adapter against only our mocks.
#include "mocks.hpp"
#include "RGBControllerKeyNames.cpp"
#include "HIDLampArrayController.cpp"
#include "RGBController_HIDLampArray.cpp"
#include "HIDLampArrayControllerDetect.cpp"

static void frame(RGBController_HIDLampArray& rgb, hid_device& fake, bool black) {
    Bytes expected(51, 0);
    expected[0] = 0x34;
    expected[1] = 6;
    expected[2] = 1; // complete in one transfer
    for (unsigned i = 0; i < 6; ++i) {
        unsigned r = black ? 0 : 7 + i, g = black ? 0 : 40 + i, b = black ? 0 : 200 + i;
        rgb.colors.at(i) = ToRGBColor(r, g, b);
        expected[3 + 2 * i] = i;
        expected[19 + 4 * i] = r;
        expected[20 + 4 * i] = g;
        expected[21 + 4 * i] = b;
        expected[22 + 4 * i] = 255;
    }
    const auto before = fake.writes.size();
    rgb.DeviceUpdateLEDs();
    require(fake.writes.size() == before + 1 && fake.writes.back() == expected,
            "expected one complete six-lamp frame");
}

static void exercise(HIDDeviceDetectorBlock& detector, Case scenario) {
    hid_device_info descriptor;
    hid_device fake{scenario};
    fixture = &fake;
    auto found = detector.function(&descriptor, detector.name);
    require(fake.opens == 1, "unexpected open count");
    const bool queried = scenario != Case::no_device && scenario != Case::no_descriptor &&
                         scenario != Case::zero_id;
    // The pinned driver sends 32 00 00 even if 31 failed or returned count 0.
    require(fake.array_reads == unsigned(queried) && fake.writes.size() == unsigned(queried),
            "initialization side effects changed");
    const bool exposed = queried && scenario != Case::no_attributes && scenario != Case::zero_count;
    require(found.size() == unsigned(exposed) && fake.lamps == (exposed ? 6u : 0u) &&
            fake.serial_reads == unsigned(exposed), "unexpected detector result");
    if (exposed) {
        std::unique_ptr<RGBController> handle(found.front());
        auto* rgb = dynamic_cast<RGBController_HIDLampArray*>(handle.get());
        require(rgb && rgb->description == detector.name && rgb->type == DEVICE_TYPE_UNKNOWN &&
                rgb->serial.empty() && rgb->zones.size() == 1 && rgb->zones[0].leds_count == 6 &&
                rgb->zones[0].type == ZONE_TYPE_MATRIX && rgb->leds.size() == 6 &&
                rgb->colors.size() == 6, "unexpected kind, layout or lamp count");
        require(rgb->modes.size() == 2 && rgb->modes[0].name == "Direct" &&
                rgb->modes[1].name == "Autonomous", "unsupported mode list");
        if (scenario == Case::normal || scenario == Case::direct_close || scenario == Case::failed_color) {
            rgb->active_mode = 0;
            rgb->DeviceUpdateMode();
            require(fake.writes.at(1) == Bytes{0x36, 0}, "host control");
            frame(*rgb, fake, false);
            if (scenario == Case::normal) {
                frame(*rgb, fake, true);
                rgb->active_mode = 1;
                rgb->DeviceUpdateMode();
                require(fake.writes.at(4) == Bytes{0x36, 1}, "firmware control");
            }
        }
        // Short array replies and failed per-lamp reads still report a
        // controller. Record that limitation without sending a color.
        const auto count = fake.writes.size();
        handle.reset();
        require(fake.writes.size() == count, "unexpected shutdown traffic");
    }
    require(fake.closes == unsigned(scenario != Case::no_device), "handle lifetime");
    fixture = nullptr;
}

int main() {
    try {
        const auto* offline = std::getenv("AIRGLOW_NO_HARDWARE");
        require(offline && !std::strcmp(offline, "1"), "set AIRGLOW_NO_HARDWARE=1");
        auto* manager = DetectionManager::get();
        auto& blocks = manager->hid_generic_detectors;
        require(blocks.size() == 1 && manager->hid_specific_detectors.empty(), "generic detector");
        auto& detector = blocks.front();
        hid_device_info info;
        require(detector.name == "HID LampArray Device" && detector.enabled_by_default &&
                detector.interface == HID_INTERFACE_ANY && detector.bus == HID_BUS_ANY &&
                detector.compare(&info) && !detector.matching_id(&info), "unexpected registration");
        info.product_id = info.vendor_id = 0; // the registration is generic
        require(detector.compare(&info), "unexpected VID/PID filter");
        info.usage = 2;
        require(!detector.compare(&info), "wrong usage accepted");
        info.usage = 1;
        info.usage_page = 0xff00;
        require(!detector.compare(&info), "vendor collection accepted");
        for (Case c : {Case::normal, Case::no_device, Case::no_descriptor, Case::zero_id,
                       Case::no_attributes, Case::zero_count, Case::short_attributes,
                       Case::no_positions, Case::direct_close, Case::failed_color}) {
            exercise(detector, c);
        }
        std::cout << R"({"lamps":6,"frames":["rgb","black"],"report":"34","range_updates":0,)"
                     R"("rejected":["no_device","no_descriptor","zero_report_id","no_attributes","zero_count"],)"
                     R"("still_exposed":["short_attributes","failed_per_lamp_reads"],)"
                     R"("query_after_failed_attributes":true,"failed_write_ignored":true,"automatic_release":false})";
    } catch (const std::exception& e) {
        std::cerr << "LampArray fixture: " << e.what() << '\n';
        return 1;
    }
}
