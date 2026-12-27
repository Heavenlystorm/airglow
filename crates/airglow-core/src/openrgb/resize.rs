//! An explicit, single-use setup operation on the hardware worker's socket.
//! No second client, retry queue, implicit default count or compensating write.
use super::setup::CONFIGURED_SIZE;
use super::*;

const PKT_ACK: u32 = 10;
const PKT_SERVER_NAME: u32 = 51;
const PKT_RESIZE_ZONE: u32 = 1000;
const PKT_SIGNAL_UPDATE: u32 = 1150;
const UPDATE_CONFIGURE_ZONE: u32 = 3;
const SETUP_TIMEOUT: Duration = Duration::from_millis(500);
const STALE: &str =
    "The OpenRGB controller list or channel layout changed. Rescan before setting up LEDs.";
const TIMEOUT: &str = "OpenRGB timed out or disconnected.";
const INVALID: &str = "OpenRGB sent an unexpected setup response.";
const EXTERNAL: &str = "Use the zone editor in your OpenRGB server, then rescan in Airglow.";

impl OpenRgbClient {
    /// Perform one user-confirmed change on the existing worker. The caller
    /// verifies the OS owner of this exact connection. In particular, a local
    /// port or a matching server name is never sufficient authorization.
    pub fn resize_zone(
        &mut self,
        request: &OpenRgbResizeRequest,
        mut managed_owner: impl FnMut(SocketAddr, SocketAddr) -> bool,
        dismissed_zone_ids: &[String],
    ) -> Result<OpenRgbStatus, String> {
        if !request.confirmed {
            return Err("Confirm the channel and connected LED count first.".into());
        }
        let controller = &request.controller;
        let slot = controller.index as usize;
        if self.is_probe_in_flight()
            || self.protocol != SDK_VERSION
            || controller.link.session_id == 0
            || self.controller_meta.get(slot) != Some(controller)
        {
            return Err(STALE.into());
        }
        let max = controller.resize_limit(request.zone_index)?;
        let zone = &controller.zones[request.zone_index];
        if request.led_count < zone.leds_min || request.led_count > max {
            return Err(format!(
                "Choose a count between {} and {max} LEDs for this channel.",
                zone.leds_min
            ));
        }
        if request.led_count == zone.led_count {
            return Err("This channel already has that LED count.".into());
        }
        if self.native_slots.get(slot) != Some(&false)
            || controller.matches_native_hid(&self.native_vid_pids)
        {
            return Err("An Airglow USB driver already owns this device.".into());
        }
        if dismissed_zone_ids
            .iter()
            .filter_map(|s| parse_zone_id(s))
            .any(|(slug, key, index)| {
                controller.matches_route_key(slug, key)
                // Every reviewed driver rebuilds the controller buffer.
                // Razer also sends all six lengths, even the empty ones.
                && (index as usize == request.zone_index
                    || controller.usb_vid_pid == Some((0x1532, 0x0f1f))
                    || controller.zones.get(index as usize).is_some_and(|z| z.led_count > 0))
            })
        {
            return Err("Restore the dismissed output before changing its setup.".into());
        }
        let (local, peer) = self.endpoints().ok_or(STALE)?;
        if !local.ip().is_loopback() || !peer.ip().is_loopback() || !managed_owner(local, peer) {
            return Err(EXTERNAL.into());
        }
        let stream = self.stream.take().ok_or(STALE)?;
        let mut attempted = false;
        let outcome = transaction(
            stream,
            request,
            &self.controller_meta,
            &mut attempted,
            || managed_owner(local, peer),
        );
        // Even a failed operation may have reached the device. Never restore
        // old slots, cached colors or mode packets on an uncertain stream.
        self.disconnect();
        match outcome {
            Ok((status, session)) => {
                self.install_session(session);
                self.last_status = status.clone();
                Ok(status)
            }
            Err(error) if attempted => Err(format!(
                "{error} The count may have changed. Rescan before trying again."
            )),
            Err(error) => Err(error.into()),
        }
    }
}

type Reply<T> = Result<T, &'static str>;

/// Compare physical identity and layout, ignoring changes to the observed
/// active mode and the ephemeral link token across the two SDK encodings.
fn same_layout(left: &OpenRgbControllerMeta, right: &OpenRgbControllerMeta) -> bool {
    left.index == right.index
        && left.name == right.name
        && left.vendor == right.vendor
        && left.device_type == right.device_type
        && left.description == right.description
        && left.version == right.version
        && left.serial == right.serial
        && left.location == right.location
        && left.link.flags == right.link.flags
        && left.link.valid == right.link.valid
        && left.link.setup_valid == right.link.setup_valid
        && left.direct_mode_index == right.direct_mode_index
        && left.link.direct_flags == right.link.direct_flags
        && left.led_count == right.led_count
        && left.zones == right.zones
}

fn expected_after(request: &OpenRgbResizeRequest) -> OpenRgbControllerMeta {
    let mut next = request.controller.clone();
    let target = &mut next.zones[request.zone_index];
    target.led_count = request.led_count;
    target.setup.configured_leds = request.led_count;
    target.setup.flags |= CONFIGURED_SIZE;
    next.led_count = 0;
    for z in &mut next.zones {
        z.start_led = next.led_count;
        next.led_count += z.led_count;
    }
    next
}

/// Drain outstanding indexed writes with an ordered descriptor request for
/// every controller before changing the socket's protocol. Repeat after the
/// change to rebuild the normal streaming route table from fresh descriptors.
fn verify_inventory(
    stream: TcpStream,
    current: &[OpenRgbControllerMeta],
    target: &OpenRgbControllerMeta,
    deadline: Instant,
) -> Reply<(OpenRgbStatus, ConnectedSession)> {
    let (status, session) =
        enumerate_controllers(stream, 6, deadline, MAX_ENUMERATION_BYTES, false);
    let session = session.ok_or(TIMEOUT)?;
    let next = &session.controller_meta;
    if next.len() != current.len()
        || next.iter().zip(current).any(|(actual, old)| {
            let expected = if old.index == target.index {
                target
            } else {
                old
            };
            !same_layout(expected, actual)
        })
        || setup::local_usb_id(&target.location) != target.usb_vid_pid
    {
        return Err(STALE);
    }
    Ok((status, session))
}

fn transaction(
    stream: TcpStream,
    request: &OpenRgbResizeRequest,
    current: &[OpenRgbControllerMeta],
    attempted: &mut bool,
    mut owned: impl FnMut() -> bool,
) -> Reply<(OpenRgbStatus, ConnectedSession)> {
    let deadline = Instant::now() + SETUP_TIMEOUT;
    let before = &request.controller;
    let (_, mut indexed) = verify_inventory(stream, current, before, deadline)?;
    let mut wire = SetupWire {
        stream: &mut indexed.stream,
        deadline,
        changed: None,
    };
    wire.version(6)?;
    let ids = wire.ids(current.len())?;
    let id = ids[before.index as usize];
    wire.verify(id, before)?;
    if !owned() {
        return Err(EXTERNAL);
    }
    // The local ownership check may have taken time. No response is
    // outstanding now, so even a partial queued event invalidates consent.
    wire.ensure_quiet()?;
    // Never use an indexed controller number for the modifying packet.
    // SDK 6 checks the server-assigned ID even if a hotplug raced this check.
    let mut payload = [0; 8];
    payload[..4].copy_from_slice(&(request.zone_index as i32).to_le_bytes());
    payload[4..].copy_from_slice(&(request.led_count as i32).to_le_bytes());
    if Instant::now() >= deadline {
        return Err(TIMEOUT);
    }
    *attempted = true;
    wire.changed = Some(id);
    wire.exchange(id, PKT_RESIZE_ZONE, &payload)?;
    let after = expected_after(request);
    wire.verify(id, &after)?;
    if wire.ids(current.len())? != ids {
        return Err(STALE);
    }
    wire.version(SDK_VERSION)?;
    verify_inventory(indexed.stream, current, &after, deadline)
}

struct SetupWire<'a> {
    stream: &'a mut TcpStream,
    deadline: Instant,
    changed: Option<u32>,
}

impl SetupWire<'_> {
    fn ensure_quiet(&mut self) -> Reply<()> {
        self.stream.set_nonblocking(true).map_err(|_| TIMEOUT)?;
        let pending = self.stream.peek(&mut [0]);
        self.stream.set_nonblocking(false).map_err(|_| TIMEOUT)?;
        match pending {
            Err(error) if error.kind() == ErrorKind::WouldBlock => Ok(()),
            Ok(0) | Err(_) => Err(TIMEOUT),
            Ok(_) => Err(STALE),
        }
    }

    fn version(&mut self, version: u32) -> Reply<()> {
        let reply = self.exchange(0, PKT_REQUEST_PROTOCOL_VERSION, &version.to_le_bytes())?;
        // Reply always carries the server maximum, even on downgrade.
        if reply != 6u32.to_le_bytes() {
            return Err(INVALID);
        }
        Ok(())
    }

    fn ids(&mut self, expected: usize) -> Reply<Vec<u32>> {
        let body = self.exchange(0, PKT_REQUEST_CONTROLLER_COUNT, &[])?;
        let mut r = BinReader::new(&body);
        if r.read_u32() != Some(expected as u32) || body.len() != 4 + expected * 4 {
            return Err(STALE);
        }
        let mut ids = Vec::with_capacity(expected);
        for _ in 0..expected {
            let id = r.read_u32().ok_or(INVALID)?;
            if ids.contains(&id) {
                return Err(STALE);
            }
            ids.push(id);
        }
        Ok(ids)
    }

    fn verify(&mut self, id: u32, expected: &OpenRgbControllerMeta) -> Reply<()> {
        let body = self.exchange(id, PKT_REQUEST_CONTROLLER_DATA, &[])?;
        let (actual, _) = parse_controller_data(expected.index, &body, 6);
        if !same_layout(expected, &actual)
            || setup::local_usb_id(&actual.location) != expected.usb_vid_pid
        {
            return Err("The channel identity or LED count did not match the OpenRGB readback.");
        }
        Ok(())
    }

    /// The pinned server replies before ACK. Protocol 6 also emits a server
    /// name on negotiation and can interleave its configuration notification
    /// with the reply. A notification never substitutes for the explicit read.
    fn exchange(&mut self, id: u32, kind: u32, body: &[u8]) -> Reply<Vec<u8>> {
        let packet = encode_packet(id, kind, body);
        if !write_batch_with_budget(
            &packet,
            || remaining_timeout(self.deadline, PACKET_READ_TIMEOUT),
            |part, timeout| {
                self.stream.set_write_timeout(Some(timeout))?;
                self.stream.write(part)
            },
        ) {
            return Err(TIMEOUT);
        }
        let downgrade = kind == PKT_REQUEST_PROTOCOL_VERSION && body == SDK_VERSION.to_le_bytes();
        let mut data = None;
        for _ in 0..MAX_SKIPPED_ASYNC_PACKETS {
            let (source, packet, bytes) =
                read_packet_with_deadline(self.stream, self.deadline).ok_or(TIMEOUT)?;
            match packet {
                PKT_DEVICE_LIST_UPDATED => return Err(STALE),
                PKT_SERVER_NAME
                    if kind == PKT_REQUEST_PROTOCOL_VERSION
                        && !downgrade
                        && source == 0
                        && bytes.last() == Some(&0) =>
                {
                    continue;
                }
                PKT_SIGNAL_UPDATE
                    if Some(source) == self.changed
                        && bytes.len() >= 8
                        && bytes[..4] == (bytes.len() as u32).to_le_bytes()
                        && bytes[4..8] == UPDATE_CONFIGURE_ZONE.to_le_bytes() =>
                {
                    continue;
                }
                PKT_ACK
                    if source == id
                        && bytes.len() == 8
                        && bytes[..4] == kind.to_le_bytes()
                        && !downgrade =>
                {
                    if bytes[4..] != 0u32.to_le_bytes() {
                        return Err("OpenRGB rejected the setup request.");
                    }
                    if kind == PKT_RESIZE_ZONE {
                        return Ok(Vec::new());
                    }
                    return data.ok_or(INVALID);
                }
                ty if ty == kind && source == id && data.is_none() && kind != PKT_RESIZE_ZONE => {
                    if downgrade {
                        return Ok(bytes);
                    }
                    data = Some(bytes);
                }
                _ => return Err(INVALID),
            }
        }
        Err(INVALID)
    }
}
