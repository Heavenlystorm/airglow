"""Build the opt-in OpenRGB server proof out of pinned, local source slices.

Keep the upstream packet handlers, queue, ACKs and reply generation. Only a
synthetic controller and one ephemeral IPv4 loopback listener are provided.
No full OpenRGB build, device enumeration, user settings or hardware calls.
"""


def server_source(lines):
    def cpp(a, b):
        return lines("NetworkServer.cpp", a, b)

    def header(a, b):
        return lines("NetworkServer.h", a, b)

    return "\n".join([
        r"""
        #include <atomic>
        #include <condition_variable>
        #include <iostream>
        #include <list>
        #include <queue>
        #include <thread>
        #ifdef _WIN32
        #include <winsock2.h>
        #pragma comment(lib, "ws2_32.lib")
        #else
        #include <sys/socket.h>
        using SOCKET = int;
        #define INVALID_SOCKET -1
        #define SOCKET_ERROR -1
        #define SD_BOTH SHUT_RDWR
        #define SD_RECEIVE SHUT_RD
        #define closesocket close
        #endif
        #undef LOG_ERROR
        // The normal client disconnect is logged as an error upstream.
        #define LOG_ERROR(...)
        #define LOG_INFO(...)
        #define LOG_WARNING(...)
        namespace StringUtils { const std::string remove_null_terminating_chars(std::string); }
        """,
        lines("StringUtils.cpp", 107, 115),
        lines("NetworkProtocol.h", 14, 219),
        lines("NetworkProtocol.cpp", 28, 28),
        lines("NetworkProtocol.cpp", 70, 83),
        header(33, 107),  # Client, controller IDs, controller and signal queues
        cpp(20, 45),
        cpp(51, 61),
        cpp(89, 144),  # NetworkClientInfo constructor and destructor
        r"""
        // Substitute the fixed in-memory registry and profile manager for
        // the application-wide resource manager. No plugins or detector.
        struct NetworkServer {
        """,
        header(181, 185),
        header(193, 199),
        header(206, 207),
        r"""
            ProfileManager* profile_manager;
            void SignalClientInfoChanged() {}
            void ListenThreadFunction(NetworkClientInfo*);
            void ClientSendThreadFunction(NetworkClientInfo*);
            void ControllerListenThread(NetworkServerControllerThread*);
            NetPacketStatus ProcessRequest_ClientProtocolVersion(NetworkClientInfo*, unsigned, unsigned char*);
            NetPacketStatus ProcessRequest_ClientString(NetworkClientInfo*, unsigned, unsigned char*);
            NetPacketStatus ProcessRequest_RGBController_ResizeZone(NetworkClientInfo*, unsigned, unsigned char*, unsigned);
            void SendReply_ControllerCount(NetworkClientInfo*);
            void SendReply_ControllerData(NetworkClientInfo*, unsigned, unsigned);
            void SendReply_ProtocolVersion(NetworkClientInfo*);
            void SendReply_ServerString(NetworkClientInfo*);
            void SendAck(NetworkClientInfo*, unsigned, unsigned, NetPacketStatus);
            void SendRequest_RGBController_SignalUpdate(RGBController*, unsigned);
            unsigned index_from_id(unsigned, unsigned, bool*);
            int recv_select(SOCKET, char*, int, int);
        };
        """,
        cpp(146, 151),  # Callback from ConfigureZone
        # Controller worker, retaining only the data request and default cases.
        # A normal server has controller workers waiting before it accepts
        # clients. The upstream wait has no predicate. Synchronize startup
        # under its existing mutex so a fast local test can't lose wakeup 1.
        "static std::atomic<bool> worker_ready{false};",
        cpp(1078, 1088),
        "worker_ready = true;",
        cpp(1089, 1129),
        cpp(1150, 1167),
        # Listener, preserving the original switch branches for packets
        # 0, 1, 40, 50 and 1000. Log requests for the Rust assertion.
        cpp(1232, 1325),
        r"""
            std::cout << header.pkt_id << ' ' << header.pkt_dev_id << ' ' << header.pkt_size;
            for (unsigned i = 0; i + 4 <= header.pkt_size && header.pkt_id != 50 && i < 8; i += 4) {
                unsigned value;
                std::memcpy(&value, data + i, sizeof(value));
                std::cout << ' ' << value;
            }
            std::cout << '\n';
        """,
        cpp(1326, 1340),
        cpp(1351, 1353),
        cpp(1478, 1480),
        cpp(1487, 1540),
        cpp(1578, 1589),
        # This test owns the joined worker and client rather than running
        # OpenRGB's daemon lifecycle. Keep them alive until the queue drains.
        "listen_done: return; }",
        cpp(1668, 1723),
        cpp(2826, 2884),  # ResizeZone and SaveConfiguration
        # Record the upstream sender's ACKs inside its send lock. The Rust
        # client verifies them independently, including device ID and status.
        "static std::vector<std::pair<unsigned, unsigned>> observed_acks;",
        cpp(3562, 3582),
        "observed_acks.emplace_back(ack_hdr.pkt_dev_id, ack_data.acked_pkt_id);",
        cpp(3583, 3717),  # count, controller data and protocol version
        cpp(3773, 3792),  # v6 server name
        # Packet 1150 is async. Check its queue entry without requiring any
        # specific ordering relative to packet 10 or the next explicit read.
        "static unsigned config_changes = 0;",
        cpp(4152, 4350),
        r"""
            if (reply_hdr.pkt_id == 1150 && reply_hdr.pkt_dev_id == 1282 &&
                update_reason == 3 && reply_hdr.pkt_size > 8) ++config_changes;
        """,
        cpp(4351, 4409),  # async sender
        cpp(4444, 4519),  # ID selection and socket reads
        r"""
        int serve(RGBController& controller, ProfileManager& profiles) {
        #ifdef _WIN32
            WSADATA data;
            if (WSAStartup(MAKEWORD(2, 2), &data)) return 10;
            using socklen = int;
        #else
            using socklen = socklen_t;
        #endif
            SOCKET listener = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
            if (listener == INVALID_SOCKET) return 11;
            sockaddr_in addr{};
            addr.sin_family = AF_INET;
            addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
            socklen length = sizeof(addr);
            if (bind(listener, (sockaddr*)&addr, length) ||
                getsockname(listener, (sockaddr*)&addr, &length) ||
                listen(listener, 1)) return 12;
            NetworkServer server{};
            server.server_name = "Airglow fixture";
            server.server_online = true;
            server.controller_updating = false;
            server.profile_manager = &profiles;
            server.controllers.push_back(&controller);
            controller.callback = RGBController_UpdateCallback;
            controller.callback_target = &server;
            NetworkServerControllerThread thread{};
            thread.id = 1282;
            thread.index = 0;
            thread.online = true;
            server.controller_ids.push_back({&controller, thread.id});
            server.controller_threads.push_back(&thread);
            std::thread worker(&NetworkServer::ControllerListenThread, &server, &thread);
            while (!worker_ready) std::this_thread::yield();
            { std::lock_guard<std::mutex> ready(thread.start_mutex); }
            std::cout << ntohs(addr.sin_port) << std::endl;
            NetworkClientInfo client;
            client.client_sock = accept(listener, nullptr, nullptr);
            closesocket(listener);
            if (client.client_sock == INVALID_SOCKET) std::exit(13);
            setsockopt(client.client_sock, IPPROTO_TCP, TCP_NODELAY, &yes, sizeof(yes));
            client.client_send_running = true;
            client.client_send_thread = new std::thread(&NetworkServer::ClientSendThreadFunction, &server, &client);
            server.ServerClients.push_back(&client);
            server.ListenThreadFunction(&client);
            {
                std::lock_guard<std::mutex> lock(thread.start_mutex);
                thread.online = false;
                thread.start_cv.notify_all();
            }
            worker.join();
            if (client.client_protocol_version != 5 || client.client_string != "Airglow" ||
                controller.zones[0].leds_count || controller.zones[1].leds_count != 12) return 14;
            const std::vector<std::pair<unsigned, unsigned>> expected_acks = {
                {0, 40}, {0, 0}, {1282, 1}, {1282, 1000}, {1282, 1}, {0, 0}
            };
            if (observed_acks != expected_acks || config_changes != 1) return 15;
            std::cerr << "Verified six SDK 6 ACKs and one queued 1150 configuration change.\n";
            return 0;
        }
        """,
    ])
