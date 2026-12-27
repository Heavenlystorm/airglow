//! Single-use managed profile transactions. Move the SDK client into a
//! bounded job while the hardware worker keeps serving HID and cooling. The
//! replacement client is dormant until the original socket has come back.
mod owner_check;

use super::{FanPower, HwDesiredState, hardware_output_disabled};
use crate::{
    lighting_setup::{Bridge, Change},
    openrgb::{OpenRgbClient, OpenRgbResizeRequest, OpenRgbStatus},
    owned_bridge::Peer,
};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const SUSPEND_RECLAIM: Duration = Duration::from_millis(40);
const EXIT_RECLAIM: Duration = Duration::from_millis(600);

#[derive(Debug)]
pub(super) struct Submission {
    pub ticket: u64,
    pub request: OpenRgbResizeRequest,
    pub rescan: u64,
    pub settings: u64,
    pub zones: u64,
    pub blackout: u64,
    pub resume: u64,
    pub suspend: u64,
}

impl Submission {
    pub fn from_request(ticket: u64, request: OpenRgbResizeRequest, hw: &HwDesiredState) -> Self {
        Self {
            ticket,
            request,
            rescan: hw.rescan_gen,
            settings: hw.openrgb_cfg_gen,
            zones: hw.zone_meta_gen,
            blackout: hw.blackout_gen,
            resume: hw.resume_gen,
            suspend: hw.suspend_fan_gen,
        }
    }
    fn routing(&self) -> Routing {
        Routing {
            rescan: self.rescan,
            settings: self.settings,
            zones: self.zones,
            resume: self.resume,
        }
    }

    fn current(&self, hw: &HwDesiredState) -> bool {
        !hw.shutdown
            && hw.fan_power == FanPower::Running
            && !hw.led_paused
            && self.routing().matches(hw)
            && self.blackout == hw.blackout_gen
            && self.suspend == hw.suspend_fan_gen
    }
}

#[derive(Clone, Copy)]
struct Routing {
    rescan: u64,
    settings: u64,
    zones: u64,
    resume: u64,
}

impl Routing {
    fn matches(self, hw: &HwDesiredState) -> bool {
        hw.openrgb_enabled
            && self.rescan == hw.rescan_gen
            && self.settings == hw.openrgb_cfg_gen
            && self.zones == hw.zone_meta_gen
            && self.resume == hw.resume_gen
    }
}

struct Transaction {
    routing: Routing,
    id: String,
    count: usize,
    previous: usize,
    cancelled: Arc<AtomicBool>,
    work: JoinHandle<(OpenRgbClient, Result<OpenRgbStatus, String>)>,
}

#[derive(Default)]
pub(super) struct Worker {
    peer: Option<Peer>,
    checks: owner_check::Checks,
    checking: Option<(Peer, owner_check::Check)>,
    transaction: Option<Transaction>,
    parked: Option<Routing>,
    pub bridge: Bridge,
    pub change: Change,
    pub ticket: u64,
    deferred_rescan: bool,
}

impl Worker {
    pub fn busy(&self) -> bool {
        self.transaction.is_some()
    }
    pub fn waiting(&self) -> bool {
        self.busy() || self.checking.is_some()
    }

    pub fn check_owner(&mut self, client: &OpenRgbClient, child: Option<u32>) -> bool {
        if self.busy() {
            return false;
        }
        let previous = self.bridge;
        let endpoints = client.endpoints();
        let peer = Peer::from_connection(endpoints, child);
        if peer != self.peer || peer.is_none() {
            self.peer = peer;
            self.bridge = if endpoints.is_none() {
                Bridge::Offline
            } else if peer.is_none() {
                Bridge::External
            } else {
                Bridge::Checking
            };
        }
        if let Some((checked, check)) = &self.checking
            && let Some(verified) = check.poll()
        {
            if Some(*checked) == peer {
                self.bridge = if verified {
                    Bridge::Managed
                } else {
                    Bridge::External
                }
            }
            self.checking = None;
        }
        if self.checking.is_none()
            && self.bridge == Bridge::Checking
            && let Some(p) = peer
        {
            match self.checks.start(p) {
                Some(check) => self.checking = Some((p, check)),
                None => self.bridge = Bridge::External,
            }
        }
        self.bridge != previous
    }

    pub fn begin(
        &mut self,
        job: Submission,
        client: &mut OpenRgbClient,
        desired: Arc<(Mutex<HwDesiredState>, Condvar)>,
        interrupted: bool,
    ) {
        self.ticket = job.ticket;
        let request = &job.request;
        let id = request.controller.zone_id(request.zone_index);
        let count = request.led_count;
        let failure = |reason: &str| Change::Failed {
            id: id.clone(),
            message: reason.to_owned(),
        };
        let Some(zone) = request.controller.zones.get(request.zone_index) else {
            self.change = failure("This output is no longer available.");
            return;
        };
        let previous = zone.led_count;
        let Some(peer) = self.peer.filter(|_| self.bridge == Bridge::Managed) else {
            self.change = failure("Use the zone editor on your OpenRGB server and rescan.");
            return;
        };
        if interrupted
            || self.busy()
            || hardware_output_disabled()
            || client.is_probe_in_flight()
            || !client.is_connected()
            || !request.confirmed
        {
            self.change =
                failure("Hardware changed. Rescan and review the channel before trying again.");
            return;
        }
        let dismissed = {
            let hw = desired.0.lock().unwrap_or_else(|p| p.into_inner());
            if !job.current(&hw) {
                self.change =
                    failure("The lighting configuration changed. Review it and try again.");
                return;
            }
            hw.dismissed_zone_ids.clone()
        };
        let mut sdk = std::mem::take(client);
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let checks = self.checks.clone();
        let routing = job.routing();
        let run = thread::Builder::new()
            .name("airglow-led-setup".into())
            .spawn(move || {
                let authorized = |local, server| {
                    if stop.load(Ordering::Acquire)
                        || !peer.matches(local, server)
                        || !checks.start(peer).is_some_and(|check| check.wait(&stop))
                    {
                        return false;
                    }
                    // Fail closed on contention or a poisoned lock. Never
                    // strand the SDK client behind an engine shutdown.
                    let Ok(hw) = desired.0.try_lock() else {
                        return false;
                    };
                    job.current(&hw) && !stop.load(Ordering::Acquire) && !hardware_output_disabled()
                };
                let result = sdk.resize_zone(&job.request, authorized, &dismissed);
                (sdk, result)
            });
        match run {
            Ok(work) => {
                self.change = Change::Applying {
                    id: id.clone(),
                    count,
                };
                self.transaction = Some(Transaction {
                    routing,
                    id,
                    count,
                    previous,
                    cancelled,
                    work,
                });
            }
            Err(_) => {
                self.change = failure("The setup worker could not start. Rescan the controller.");
                self.deferred_rescan = true;
            }
        }
    }

    pub fn poll(&mut self, client: &mut OpenRgbClient, interrupt: bool) -> Option<OpenRgbStatus> {
        let job = self.transaction.as_ref()?;
        if interrupt {
            job.cancelled.store(true, Ordering::Release);
            self.deferred_rescan = true;
        }
        if !job.work.is_finished() {
            return None;
        }
        let job = self.transaction.take()?;
        let Transaction {
            id,
            count,
            previous,
            work,
            ..
        } = job;
        let result = match work.join() {
            Ok((sdk, result)) => {
                *client = sdk;
                result
            }
            Err(_) => Err("Setup stopped unexpectedly. Rescan before trying again.".into()),
        };
        if self.deferred_rescan {
            client.disconnect();
            self.change=Change::Failed{id,message:"The connection changed during setup. Check the current LED count before retrying.".into()};
            return None;
        }
        match result {
            Ok(status) => {
                let session = client
                    .controller_meta()
                    .iter()
                    .find(|c| {
                        c.zones
                            .iter()
                            .any(|z| c.zone_id(z.index) == id && z.led_count == count)
                    })
                    .map(|m| m.link.session_id)
                    .unwrap_or_default();
                self.change = if session == 0 {
                    Change::Failed {
                        id,
                        message: "The verified output is no longer available. Rescan.".into(),
                    }
                } else {
                    Change::Verified {
                        id,
                        count,
                        previous,
                        session,
                    }
                };
                Some(status)
            }
            Err(message) => {
                self.change = Change::Failed { id, message };
                self.deferred_rescan = !client.is_connected();
                self.peer = None;
                self.bridge = Bridge::Checking;
                None
            }
        }
    }
    /// Called only after cooling has been handed off. Never wait here for
    /// process inspection or a network reply. An unfinished job keeps the
    /// sole SDK stream until reclaim_blackout or poll on wake.
    pub fn park(&mut self, client: &mut OpenRgbClient, queued: Option<Submission>) -> bool {
        let mut id = None;
        if let Some(active) = self.transaction.as_ref() {
            active.cancelled.store(true, Ordering::Release);
            self.parked = Some(active.routing);
            if !active.work.is_finished() {
                self.deferred_rescan = true;
                self.peer = None;
                self.bridge = Bridge::Offline;
                return true;
            }
            if let Some(active) = self.transaction.take() {
                id = Some(active.id);
                if let Ok((returned, _)) = active.work.join() {
                    *client = returned;
                }
            }
        }
        if let Some(job) = queued {
            self.parked.get_or_insert_with(|| job.routing());
            self.ticket = job.ticket;
            id = Some(job.request.controller.zone_id(job.request.zone_index));
        }
        let Some(id) = id else {
            return false;
        };
        self.change=Change::Failed{id,message:"Lighting setup was interrupted. Rescan and review the current LED count before retrying.".into()};
        self.deferred_rescan = true;
        self.peer = None;
        self.bridge = Bridge::Offline;
        true
    }

    /// The caller has already handed off cooling. Recover the original
    /// socket for its normal blackout path, with no background write or
    /// retry. None is reserved for final hardware-thread cleanup.
    pub fn reclaim_blackout(
        &mut self,
        client: &mut OpenRgbClient,
        desired: &(Mutex<HwDesiredState>, Condvar),
        expected: Option<(u64, u64)>,
    ) -> bool {
        let budget = if expected.is_some() {
            SUSPEND_RECLAIM
        } else {
            EXIT_RECLAIM
        };
        self.reclaim_parked(client, desired, expected, budget) && client.is_connected()
    }

    fn reclaim_parked(
        &mut self,
        client: &mut OpenRgbClient,
        desired: &(Mutex<HwDesiredState>, Condvar),
        expected: Option<(u64, u64)>,
        budget: Duration,
    ) -> bool {
        if self.parked.is_none() {
            return !self.busy();
        }
        let deadline = Instant::now() + budget;
        loop {
            // Never hold the engine lock while waiting, joining or sending
            // a frame. A wake or a newer sleep may supersede this request
            // even while the old job is returning its client.
            {
                let Ok(hw) = desired.0.try_lock() else {
                    return false;
                };
                if self.parked.is_none_or(|routing| !routing.matches(&hw))
                    || expected.is_some_and(|(blackout, resume)| {
                        hw.shutdown
                            || !hw.led_paused
                            || hw.fan_power == FanPower::Running
                            || hw.blackout_gen != blackout
                            || hw.resume_gen != resume
                    })
                {
                    return false;
                }
            }
            let Some(job) = &self.transaction else {
                return true;
            };
            if job.work.is_finished() {
                self.park(client, None);
                // Check the generations one last time after joining.
                continue;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            thread::sleep(remaining.min(Duration::from_millis(2)));
        }
    }

    pub fn take_rescan(&mut self) -> bool {
        if self.busy() {
            return false;
        }
        self.parked = None;
        std::mem::take(&mut self.deferred_rescan)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(job) = self.transaction.take() {
            // Cooling is already parked. The writer has a socket deadline
            // and cancellation-aware owner waits. Only the read-only OS
            // probe can outlive it. Never detach a possible device writer.
            job.cancelled.store(true, Ordering::Release);
            let _ = job.work.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    mod loopback;
    fn queued() -> Submission {
        let mut m = crate::openrgb::parse_controller_data(
            0,
            include_bytes!("../openrgb/fixtures/node-pro-v5-0.bin"),
            5,
        )
        .0;
        m.link.server_protocol = 6;
        m.link.session_id = 6;
        let request = OpenRgbResizeRequest {
            controller: m,
            zone_index: 1,
            led_count: 12,
            confirmed: true,
        };
        Submission::from_request(13, request, &HwDesiredState::default())
    }

    #[test]
    fn parked_jobs_fail_visibly_and_never_come_back_after_a_wake() {
        let mut worker = Worker::default();
        let mut client = OpenRgbClient::new();
        assert!(worker.park(&mut client, Some(queued())));
        assert_eq!(worker.ticket, 13);
        assert!(matches!(&worker.change,Change::Failed{id,..} if id.ends_with("/z1")));
        assert!(worker.take_rescan());
        assert!(!worker.busy() && !worker.take_rescan());
        let cancel = Arc::new(AtomicBool::new(false));
        let (send, wait) = std::sync::mpsc::channel();
        worker.change = Change::Applying {
            id: "frame".into(),
            count: 12,
        };
        worker.transaction = Some(Transaction {
            routing: queued().routing(),
            id: "frame".into(),
            count: 12,
            previous: 0,
            cancelled: cancel.clone(),
            work: thread::spawn(move || {
                // The worker must park without waiting for a slow owner lookup.
                wait.recv_timeout(std::time::Duration::from_secs(3))
                    .unwrap();
                (OpenRgbClient::new(), Err("interrupted".to_owned()))
            }),
        });
        assert!(worker.park(&mut client, None));
        assert!(cancel.load(Ordering::Acquire));
        assert!(worker.busy() && worker.change.pending());
        assert!(!worker.take_rescan());
        send.send(()).unwrap();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while worker.busy() {
            assert!(std::time::Instant::now() < end);
            worker.poll(&mut client, false);
            thread::yield_now();
        }
        assert!(worker.take_rescan());
        assert!(matches!(&worker.change,Change::Failed{id,..} if id=="frame"));
        assert!(!worker.park(&mut client, None));
    }

    #[test]
    fn all_intervening_changes_invalidate_an_uncommitted_request() {
        let job = queued();
        let mut hw = HwDesiredState {
            openrgb_enabled: true,
            ..Default::default()
        };
        assert!(job.current(&hw));
        for operation in 0..10 {
            match operation {
                0 => hw.shutdown = true,
                1 => hw.led_paused = true,
                2 => hw.openrgb_enabled = false,
                3 => hw.rescan_gen += 1,
                4 => hw.openrgb_cfg_gen += 1,
                5 => hw.zone_meta_gen += 1,
                6 => hw.blackout_gen += 1,
                7 => hw.resume_gen += 1,
                8 => hw.suspend_fan_gen += 1,
                _ => hw.fan_power = FanPower::Suspended,
            }
            assert!(!job.current(&hw));
            hw = HwDesiredState {
                openrgb_enabled: true,
                ..Default::default()
            };
        }
    }

    fn suspended() -> (Mutex<HwDesiredState>, Condvar) {
        let mut hw = HwDesiredState {
            openrgb_enabled: true,
            ..Default::default()
        };
        hw.park_fans(FanPower::Suspended, true, 1);
        (Mutex::new(hw), Condvar::new())
    }

    fn in_flight(finish: impl FnOnce() + Send + 'static) -> (Worker, std::sync::mpsc::Sender<()>) {
        let (send, wait) = std::sync::mpsc::channel();
        let transaction = Transaction {
            routing: queued().routing(),
            id: "output".into(),
            count: 12,
            previous: 0,
            cancelled: Arc::default(),
            work: thread::spawn(move || {
                wait.recv_timeout(Duration::from_secs(3)).unwrap();
                finish();
                (OpenRgbClient::new(), Err("cancelled".to_owned()))
            }),
        };
        let mut worker = Worker::default();
        worker.change = Change::Applying {
            id: "output".into(),
            count: 12,
        };
        worker.transaction = Some(transaction);
        (worker, send)
    }

    #[test]
    fn only_a_current_sleep_can_reclaim_the_returned_client() {
        let desired = suspended();
        let mut client = OpenRgbClient::new();
        let (mut worker, release) = in_flight(|| {});
        assert!(worker.park(&mut client, None));
        release.send(()).unwrap();
        let current = Some((1, 0));
        assert!(worker.reclaim_parked(&mut client, &desired, current, Duration::from_secs(2)));
        assert!(!worker.busy());
        assert!(matches!(worker.change, Change::Failed { .. }));
        // Even current generations cannot authorize a disconnected socket.
        assert!(!worker.reclaim_blackout(&mut client, &desired, current));
        desired
            .0
            .lock()
            .unwrap()
            .park_fans(FanPower::Suspended, true, 2);
        assert!(!worker.reclaim_parked(&mut client, &desired, current, Duration::ZERO));
        assert!(worker.reclaim_parked(&mut client, &desired, Some((2, 0)), Duration::ZERO));
        assert!(worker.take_rescan());
        assert!(!worker.take_rescan());
    }

    #[test]
    fn wake_or_routing_change_during_reclaim_never_authorizes_a_late_blackout() {
        for change in 0..6 {
            let desired = Arc::new(suspended());
            let during_return = desired.clone();
            let mut client = OpenRgbClient::new();
            let (mut worker, release) = in_flight(move || {
                let mut hw = during_return.0.lock().unwrap();
                match change {
                    0 => hw.resume_fans(),
                    1 => hw.rescan_gen += 1,
                    2 => hw.openrgb_cfg_gen += 1,
                    3 => hw.zone_meta_gen += 1,
                    4 => hw.openrgb_enabled = false,
                    _ => hw.park_fans(FanPower::Suspended, true, 2),
                }
            });
            assert!(worker.park(&mut client, None));
            release.send(()).unwrap();
            assert!(!worker.reclaim_parked(
                &mut client,
                &desired,
                Some((1, 0)),
                Duration::from_secs(2)
            ));
            // A late return goes through interrupt/rescan on wake. It can
            // never turn that old blackout into a new SDK setup request.
            let end = Instant::now() + Duration::from_secs(2);
            while worker.busy() {
                assert!(Instant::now() < end);
                assert!(worker.poll(&mut client, true).is_none());
                thread::yield_now();
            }
            assert!(worker.take_rescan());
            assert!(matches!(worker.change, Change::Failed { .. }));
            assert!(desired.0.lock().unwrap().resize.is_none());
        }
    }

    #[test]
    fn blackout_budget_expiry_keeps_the_only_writer_until_shutdown_or_wake() {
        let desired = suspended();
        let mut client = OpenRgbClient::new();
        let (mut worker, release) = in_flight(|| {});
        assert!(worker.park(&mut client, None));
        assert!(!worker.reclaim_parked(&mut client, &desired, Some((1, 0)), Duration::ZERO));
        assert!(worker.busy());
        assert!(!worker.take_rescan());
        desired.0.lock().unwrap().shutdown = true;
        release.send(()).unwrap();
        assert!(worker.reclaim_parked(&mut client, &desired, None, Duration::from_secs(2)));
        assert!(worker.take_rescan());
        assert!(worker.parked.is_none());
        assert!(!worker.busy());
    }

    #[test]
    fn moves_the_only_stream_back_before_servicing_a_rescan() {
        let mut client = OpenRgbClient::new();
        let mut worker = Worker::default();
        let (send, wait) = std::sync::mpsc::channel();
        worker.transaction = Some(Transaction {
            routing: queued().routing(),
            id: "test".into(),
            count: 8,
            previous: 0,
            cancelled: Arc::default(),
            work: thread::spawn(move || {
                let _ = wait.recv_timeout(std::time::Duration::from_secs(3));
                (OpenRgbClient::new(), Err("Timed out.".into()))
            }),
        });
        assert!(worker.busy());
        assert!(worker.poll(&mut client, true).is_none());
        assert!(!worker.take_rescan());
        send.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while worker.busy() {
            assert!(std::time::Instant::now() < deadline);
            worker.poll(&mut client, false);
            std::thread::yield_now();
        }
        assert!(worker.take_rescan());
        assert!(!worker.take_rescan());
        assert!(matches!(worker.change, Change::Failed { .. }));
    }
}
