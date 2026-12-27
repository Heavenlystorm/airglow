"""Reproduce the ORGB payloads in this directory from the pinned local source.

Run python generate.py PATH_TO_PINNED_TAR_GZ_OR_TREE with cl (MSVC developer shell)
or c++ on PATH. The harness supplies fictitious identity strings and no HID
code. A second process checks the saved configuration after exit. The Rust
integration test passes --serve for a separate, one-client loopback proof.
"""
from contextlib import contextmanager
from hashlib import sha256
from pathlib import Path
from shutil import which
from subprocess import run
from sys import argv, stderr
from tarfile import open as open_tar
from tempfile import TemporaryDirectory

ROOT = "OpenRGB-8e16de27858cf2be6af54a33ce003df74cb9fd3e"
DIGEST = "92839b6703e2ff1355adb374dfc92666489fcbe3ac2ed721fa6f0ef1e44845c1"


# Names and contents of the exact files consumed by the C++ fixture.
# This lets Linux CI reuse the verified local bridge checkout without
# introducing a second network fetch or depending on Git archive metadata.
INPUTS = (
    "RGBController/RGBControllerInterface.h",
    "RGBController/RGBController.h",
    "RGBController/RGBController.cpp",
    "Controllers/CorsairLightingNodeController/CorsairLightingNodeController.h",
    "Controllers/CorsairLightingNodeController/RGBController_CorsairLightingNode.cpp",
    "Controllers/CorsairLightingNodeController/CorsairLightingNodeControllerDetect.cpp",
    "Controllers/NollieController/NollieController.h",
    "Controllers/NollieController/NollieController.cpp",
    "Controllers/NollieController/NollieDevices.h",
    "Controllers/NollieController/NollieDevices.cpp",
    "Controllers/NollieController/NollieControllerDetect.cpp",
    "Controllers/NollieController/RGBController_Nollie.cpp",
    "Controllers/RazerController/RazerDevices.h",
    "Controllers/RazerController/RazerDevices.cpp",
    "Controllers/RazerController/RazerController/RazerController.h",
    "Controllers/RazerController/RazerController/RGBController_RazerAddressable.h",
    "Controllers/RazerController/RazerController/RGBController_RazerAddressable.cpp",
    "Controllers/GoveeController/RGBController_Govee.cpp",
    "Controllers/GoveeController/GoveeController.cpp",
    "Controllers/DDPController/DDPController.h",
    "Controllers/DDPController/RGBController_DDP.cpp",
    "ProfileManager.cpp",
    "NetworkServer.cpp",
    "NetworkServer.h",
    "StringUtils.cpp",
    "NetworkProtocol.h",
    "NetworkProtocol.cpp",
    "dependencies/json/nlohmann/json.hpp",
)
TREE_DIGEST = "1ab92fc5f755f77f7b2b2bc1080ee48af900c0257aea5602b64bcf67100794cc"


def checked_files(source):
    digest = sha256()
    for name in INPUTS:
        digest.update(name.encode() + b"\0" + sha256(source[name]).digest())
    if digest.hexdigest() != TREE_DIGEST:
        raise ValueError("The controller fixture requires unmodified OpenRGB 8e16de2 sources")
    return source


@contextmanager
def pinned_source(archive):
    if archive.is_dir():
        root = archive.resolve(strict=True)
        files = {}
        for name in INPUTS:
            path = root / name
            if (not path.is_file() or path.resolve() != path or path.stat().st_size > 8 * 1024 * 1024):
                raise ValueError("Unexpected OpenRGB source path or size")
            files[name] = path.read_bytes()
    else:
        if sha256(archive.read_bytes()).hexdigest() != DIGEST:
            raise ValueError("Expected the pinned openrgb-8e16de2.tar.gz")
        with open_tar(archive) as source:
            files = {name: source.extractfile(ROOT + "/" + name).read() for name in INPUTS}
    yield checked_files(files)


def sizing_source(lines):
    """Keep the original RGB constructors, device tables and resize callbacks.
    Stop at in-memory, synthetic identity and device I/O boundaries."""
    corsair = "Controllers/CorsairLightingNodeController/"
    nollie = "Controllers/NollieController/"
    razer = "Controllers/RazerController/"
    argb = razer + "RazerController/RGBController_RazerAddressable."
    return "\n".join([
        r"""
        #define REGISTER_HID_DETECTOR(name, detector, vid, pid) constexpr auto pid##_name = name
        struct CorsairLightingNodeController {
            std::string name, location, serial;
            auto GetNameString() { return name; }
            auto GetFirmwareString() { return "1.2.3"; }
            auto GetLocationString() { return "HID: " + location; }
            auto GetSerialString() { return serial; }
        };
        struct RGBController_CorsairLightingNode : RGBController {
            CorsairLightingNodeController* controller;
            std::vector<unsigned int> leds_channel;
            RGBController_CorsairLightingNode(CorsairLightingNodeController*);
            void SetupModes();
            void SetupZones();
            void DeviceConfigureZone(int) override;
        };
        """,
        lines(corsair + "CorsairLightingNodeControllerDetect.cpp", 17, 19),
        lines(corsair + "CorsairLightingNodeControllerDetect.cpp", 44, 45),
        lines(corsair + "RGBController_CorsairLightingNode.cpp", 25, 39),
        lines(corsair + "RGBController_CorsairLightingNode.cpp", 48, 381),
        "namespace nollie { using hid_device = void;",
        lines(nollie + "NollieDevices.h", 19, 63),
        lines(nollie + "NollieDevices.cpp", 17, 193),
        lines(nollie + "NollieControllerDetect.cpp", 36, 37),
        lines(nollie + "NollieController.h", 20, 57),
        lines(nollie + "NollieController.cpp", 18, 50),
        lines(nollie + "NollieController.cpp", 65, 112),
        """
        std::string NollieController::GetSerialString() { return "MOCK-" + name; }
        void NollieController::SetMos(bool) { std::abort(); }
        void NollieController::InitChLEDs(unsigned int*, int) { std::abort(); }
        struct RGBController_Nollie : RGBController {
            NollieController* controller;
            std::vector<unsigned int> leds_channel;
            RGBController_Nollie(NollieController*);
            void SetupZones();
            void DeviceConfigureZone(int) override;
        };
        """,
        lines(nollie + "RGBController_Nollie.cpp", 27, 46),
        lines(nollie + "RGBController_Nollie.cpp", 55, 154),
        "} // namespace nollie",
        "#undef REGISTER_HID_DETECTOR",
        "struct keyboard_keymap_overlay_values;",
        lines(razer + "RazerDevices.h", 23, 23),
        lines(razer + "RazerDevices.h", 32, 32),
        lines(razer + "RazerDevices.h", 257, 257),
        lines(razer + "RazerDevices.h", 286, 305),
        lines(razer + "RazerController/RazerController.h", 102, 110),
        lines(razer + "RazerDevices.cpp", 8732, 8798),
        lines(argb + "h", 17, 26),
        """
        const razer_device* device_list[] = {&chromaargb_device};
        struct RazerController {
            std::string location;
            std::vector<unsigned> sent;
            auto GetName() { return chromaargb_device.name; }
            auto GetDeviceIndex() { return 0; }
            auto GetDeviceType() { return chromaargb_device.type; }
            auto GetDeviceLocation() { return "HID: " + location; }
            auto GetFirmwareString() { return "v1.0"; }
            auto GetSerialString() { return "MOCK-ARGB"; }
            bool SupportsWave() { return true; }
            bool SupportsReactive() { return false; }
            void SetAddressableZoneSizes(unsigned a,unsigned b,unsigned c,unsigned d,unsigned e,unsigned f) {
                sent = {a,b,c,d,e,f};
            }
        };
        struct RGBController_RazerAddressable : RGBController {
            RazerController* controller;
            RGBController_RazerAddressable(RazerController*);
            void SetupZones();
            void DeviceConfigureZone(int) override;
        };
        """,
        lines(argb + "cpp", 27, 123),
        lines(argb + "cpp", 132, 248),
    ])


def generate(archive, serve=False, check=False):
    with pinned_source(archive) as files:
        def lines(name, start, end):
            return "\n".join(files[name].decode().splitlines()[start - 1:end])

        core = "RGBController/RGBController."
        corsair = "Controllers/CorsairLightingNodeController/"
        govee = "Controllers/GoveeController/"
        ddp = "Controllers/DDPController/"
        peer = ""
        if serve:
            from loopback import server_source
            peer = server_source(lines)
        code = "\n".join([
            "#define NOMINMAX",
            "#include <cstdio>\n#include <fstream>\n#include <mutex>\n#include <shared_mutex>\n#include <filesystem>",
            '#include "json.hpp"\nusing nlohmann::json;\nnamespace filesystem = std::filesystem;',
            lines("RGBController/RGBControllerInterface.h", 15, 17),
            lines("RGBController/RGBControllerInterface.h", 20, 463),
            lines(corsair + "CorsairLightingNodeController.h", 59, 87),
            "struct RGBController {",
            lines(core + "h", 204, 217),
            lines(core + "h", 230, 242),
            lines(core + "h", 252, 300),
            """
                auto GetFlags() {return flags;}
                auto GetLocation() {return location;}
                auto GetName() {return name;}
                auto GetVersion() {return version;}
                auto GetSerial() {return serial;}
                auto GetDescription() {return description;}
                auto GetDeviceType() {return type;}
                auto GetZoneCount() {return zones.size();}
                auto GetZoneFlags(int i) {return zones.at(i).flags;}
                auto GetZoneName(int i) {return zones.at(i).name;}
                auto GetZoneType(int i) {return zones.at(i).type;}
                auto GetZoneLEDsMin(int i) {return zones.at(i).leds_min;}
                auto GetZoneLEDsMax(int i) {return zones.at(i).leds_max;}
                void ConfigureDevice(unsigned, std::string) {}
                void SetDeviceSpecificConfiguration(json) {}
                void SetDeviceSpecificZoneConfiguration(int, json) {}
                static bool CompareControllers(RGBController*, RGBController*) {std::abort();}
                void ConfigureZone(int, zone);
                void ResizeZone(int, int);
                virtual void DeviceConfigureZone(int) {}
                RGBControllerCallback callback = nullptr;
                void* callback_target = nullptr;
                void SignalUpdate(unsigned reason) {
                    if (callback) callback(callback_target, reason, this);
                }
            };
            """,
            lines(core + "cpp", 2200, 2288),
            lines(core + "cpp", 2326, 2394),
            lines(core + "cpp", 2477, 3404),
            lines(core + "cpp", 4059, 4630),
            sizing_source(lines),
            # Only the LAN providers' metadata and layout routines. Omit
            # sockets, keepalive threads and all device/command code.
            lines(govee + "RGBController_Govee.cpp", 31, 64),
            """
            struct GoveeController {
                std::string ip_address = "192.168.42.91";
                std::string sku;
                std::string bleVersionHard, bleVersionSoft, wifiVersionHard, wifiVersionSoft;
                std::string GetSku();
                std::string GetLocation();
                std::string GetVersion();
            };
            struct RGBController_Govee : RGBController {
                GoveeController* controller;
                bool razer_supported;
                RGBController_Govee(GoveeController* controller) : controller(controller) {
            """,
            lines(govee + "RGBController_Govee.cpp", 74, 104),
            """
                }
                void SetupZones();
            };
            """,
            lines(govee + "GoveeController.cpp", 82, 98),
            lines(govee + "RGBController_Govee.cpp", 122, 252),
            lines(ddp + "DDPController.h", 51, 57),
            """
            struct RGBController_DDP : RGBController {
                std::vector<DDPDevice> devices;
                RGBController_DDP(std::vector<DDPDevice>);
                void SetupZones();
            };
            """,
            lines(ddp + "RGBController_DDP.cpp", 23, 47),
            lines(ddp + "RGBController_DDP.cpp", 50, 51),
            lines(ddp + "RGBController_DDP.cpp", 60, 126),
            # Only configuration loading, no profile state or hardware output.
            """
            using RGBController_Dummy = RGBController;
            struct ResourceManager {
                static ResourceManager* get() {static ResourceManager manager; return &manager;}
                std::vector<RGBController*> devices;
                auto GetRGBControllers() {return devices;}
                bool IsLocalClient() {return false;}
            };
            #define LOG_ERROR(...) std::abort()
            #define OPENRGB_PROFILE_VERSION 6
            namespace JsonUtils {
                void JsonParse(std::string text, json& dst) {if (!text.empty()) dst=json::parse(text);}
            }
            struct ProfileManager {
                std::mutex configuration_save_mutex;
                filesystem::path configuration_directory = ".";
                std::vector<RGBController*> manually_configured_rgb_controllers;
                bool SaveConfiguration();
                json ReadProfileFileJSON(filesystem::path);
                std::vector<RGBController*> GetControllerListFromProfileJson(json);
                std::vector<RGBController*> GetControllerListFromSavedConfiguration();
                bool LoadControllerConfiguration(RGBController*);
                bool LoadControllerFromListWithOptions(std::vector<RGBController*>&, RGBController*, bool, bool);
            };
            """,
            lines("ProfileManager.cpp", 326, 346),
            lines("ProfileManager.cpp", 353, 362),
            lines("ProfileManager.cpp", 464, 467),
            lines("ProfileManager.cpp", 904, 1033),
            lines("ProfileManager.cpp", 1306, 1437),
            lines("ProfileManager.cpp", 1537, 1539),
            lines("ProfileManager.cpp", 1562, 1563),
            lines("ProfileManager.cpp", 1686, 1718),
            peer,
            r"""
            void write_fixture(RGBController& c, unsigned v, std::string name) {
                c.flags = CONTROLLER_FLAG_LOCAL;
                unsigned length = 4 + c.GetDeviceDescriptionSize(&c, v);
                std::vector<unsigned char> data(length);
                std::memcpy(data.data(), &length, 4);
                auto end = c.GetDeviceDescriptionData(data.data() + 4, &c, v);
                if (end != data.data() + length) std::abort();
                std::ofstream out(name + ".bin", std::ios::binary);
                out.write((char *)data.data(), length);
                if (!out) std::abort();
            }
            std::string path(unsigned vid, unsigned pid, const char* interface_id = "") {
                char text[96];
                std::snprintf(text, sizeof(text), R"(\\?\hid#vid_%04x&pid_%04x%s#fixture-instance#{mock})",
                    vid, pid, interface_id);
                return text;
            }
            void exercise(RGBController& c, unsigned target, std::string model, ProfileManager* reload) {
                c.flags = CONTROLLER_FLAG_LOCAL;
                ResourceManager::get()->devices.push_back(&c);
                if (reload) {
                    auto serial = c.serial;
                    c.serial = "ANOTHER-UNIT";
                    if (reload->LoadControllerConfiguration(&c) || !c.colors.empty()) std::abort();
                    c.serial = serial;
                    if (!reload->LoadControllerConfiguration(&c) || c.colors.size() != 12 ||
                        c.zones.at(target).leds_count != 12 ||
                        !(c.zones[target].flags & ZONE_FLAG_MANUALLY_CONFIGURED_SIZE)) std::abort();
                    return;
                }
                for (int size : {0, 12}) {
                    if (size) c.ResizeZone(target, size);
                    for (unsigned v : {5, 6}) {
                        write_fixture(c, v, model + "-v" + std::to_string(v) + "-" + std::to_string(size));
                    }
                }
            }
            int main(int argc, char**) {
                CorsairLightingNodeController pro{CORSAIR_LIGHTING_NODE_PRO_PID_name,
                    path(CORSAIR_VID, CORSAIR_LIGHTING_NODE_PRO_PID), "AIRGLOW-FIXTURE-01"};
                RGBController_CorsairLightingNode c(&pro);
                ProfileManager profiles;
                """,
            """
                if (argc > 2) {
                    c.flags = CONTROLLER_FLAG_LOCAL;
                    ResourceManager::get()->devices.push_back(&c);
                    return serve(c, profiles);
                }
            """ if serve else "",
            """
                auto reload = argc > 1 ? &profiles : nullptr;
                if (reload) profiles.manually_configured_rgb_controllers =
                    profiles.GetControllerListFromSavedConfiguration();
                exercise(c, 1, "node-pro", reload);
            """,
            "return 0;" if serve else """
                CorsairLightingNodeController core{CORSAIR_LIGHTING_NODE_CORE_PID_name,
                    path(CORSAIR_VID, CORSAIR_LIGHTING_NODE_CORE_PID), "MOCK-CORE"};
                RGBController_CorsairLightingNode core_rgb(&core);
                nollie::NollieController n8(nullptr, path(NOLLIE8_VID, NOLLIE8_PID).c_str(),
                    NOLLIE8_VID, NOLLIE8_PID, nollie::NOLLIE8_PID_name);
                nollie::NollieController n16(nullptr, path(NOLLIE16_VID, NOLLIE16_PID).c_str(),
                    NOLLIE16_VID, NOLLIE16_PID, nollie::NOLLIE16_PID_name);
                nollie::RGBController_Nollie rgb8(&n8), rgb16(&n16);
                // RazerControllerDetect.cpp:464 registers interface 0 of the paired HID.
                RazerController razer{path(RAZER_VID, chromaargb_device.pid, "&mi_00")};
                RGBController_RazerAddressable argb(&razer);
                exercise(core_rgb, 0, "node-core", reload);
                exercise(rgb8, 7, "nollie8", reload);
                exercise(rgb16, 15, "nollie16", reload);
                exercise(argb, 5, "razer-argb", reload);
                if (razer.sent != std::vector<unsigned>{0,0,0,0,0,12}) return 7;
                if (reload) {
                    // This callback passes six lengths at once. Check a change
                    // and a restoration without overwriting the reloaded sibling.
                    argb.ResizeZone(0, 80);
                    if (razer.sent != std::vector<unsigned>{80,0,0,0,0,12}) return 8;
                    argb.ResizeZone(0, 0);
                    if (razer.sent != std::vector<unsigned>{0,0,0,0,0,12}) return 9;
                    return 0;
                }
            """,
            r"""
                if (!profiles.SaveConfiguration()) return 6;
                for (std::string sku : {"H6022", "H6046", "H612F", "H619A", "H70B1", "H607C", "H9999", ""}) {
                    GoveeController device;
                    device.sku = sku;
                    RGBController_Govee g(&device);
                    write_fixture(g, 5, "govee-" + (sku.empty() ? "unknown" : sku));
                }
                RGBController_DDP d({{"Desk", "192.168.42.92", 4048, 24}});
                write_fixture(d, 5, "ddp");
                RGBController_DDP group({{"Desk", "192.168.42.92", 4048, 24},
                                         {"Lamp", "192.168.42.92", 4048, 12}});
                write_fixture(group, 5, "ddp-group");
            }
            """,
        ])
        header = files["dependencies/json/nlohmann/json.hpp"]
    with TemporaryDirectory() as work:
        Path(work, "json.hpp").write_bytes(header)
        Path(work, "fixture.cpp").write_text(code, encoding="utf-8")
        args = (["cl", "/nologo", "/std:c++17", "/EHsc", "/Fe:fixture.exe", "fixture.cpp"]
                if which("cl") else ["c++", "-std=c++17", "-pthread", "fixture.cpp", "-o", "fixture.exe"])
        run(args, cwd=work, check=True, stdout=stderr, timeout=90)
        exe = str(Path(work, "fixture.exe"))
        run([exe, "sdk", "peer"] if serve else [exe], cwd=work, check=True, timeout=15)
        run([exe, "reload"], cwd=work, check=True, timeout=10)
        if serve:
            print("Verified 0 + 12 LEDs after a new process loaded Configuration.json.")
            return
        print("Verified the five sizing models after a new process loaded Configuration.json.")
        produced = {file.name: file.read_bytes() for file in Path(work).glob("*.bin")}
        if check:
            expected = {p.name: p.read_bytes() for p in Path(__file__).parent.glob("*.bin")}
            if not produced or produced != expected:
                raise ValueError("SDK fixtures differ from the pinned serializer")
            print(f"Verified all {len(produced)} SDK descriptors byte for byte.")
        else:
            for name, payload in produced.items():
                Path(__file__).with_name(name).write_bytes(payload)


if __name__ == "__main__":
    if len(argv) < 2 or argv[2:] not in ([], ["--serve"], ["--check"]):
        raise SystemExit("Usage: generate.py <pinned archive or tree> [--serve | --check]")
    generate(Path(argv[1]), serve=argv[2:] == ["--serve"], check=argv[2:] == ["--check"])
