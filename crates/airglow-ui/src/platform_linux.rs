//! Single-instance activation and Linux desktop power events. The abstract
//! socket is released by the kernel on exit, including a crash or SIGKILL.
use crate::platform::{PowerSessionEvent, SingleInstanceResult};
use iced::futures::StreamExt;
use std::io;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixDatagram};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use tokio::sync::oneshot;

type Wake = Arc<dyn Fn() + Send + Sync>;

/// Only navigation can cross the activation socket. Never forward a command
/// line, an arbitrary UI message or any hardware/configuration parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Activation {
    Show,
    Arrange,
    SetupGuide,
}

impl Activation {
    fn for_launch(launch: &crate::LaunchFlags) -> Option<Self> {
        if launch.background {
            None
        } else if launch.arrange && launch.tab == crate::Tab::Lighting {
            Some(Self::Arrange)
        } else if launch.setup_guide && launch.show_guide(false) {
            Some(Self::SetupGuide)
        } else {
            Some(Self::Show)
        }
    }

    fn packet(self) -> &'static [u8] {
        match self {
            Self::Show => b"show",
            Self::Arrange => b"arrange",
            Self::SetupGuide => b"setup-guide",
        }
    }

    fn decode(packet: &[u8]) -> Option<Self> {
        [Self::Show, Self::Arrange, Self::SetupGuide]
            .into_iter()
            .find(|action| action.packet() == packet)
    }

    pub(crate) fn navigation(self) -> Option<crate::Message> {
        match self {
            Self::Show => None,
            Self::Arrange => Some(crate::Message::OpenPcLayout),
            Self::SetupGuide => Some(crate::Message::OpenSetupGuide(crate::SetupGoal::Lighting)),
        }
    }
}

pub struct SingleInstanceGuard {
    socket: UnixDatagram,
    requested: Arc<Mutex<Option<Activation>>>,
    stopping: Arc<AtomicBool>,
    watcher: Option<JoinHandle<()>>,
}

impl SingleInstanceGuard {
    pub(crate) fn acquire_for_launch(launch: &crate::LaunchFlags) -> SingleInstanceResult {
        let tag = if airglow_core::engine::hardware_output_disabled() {
            std::env::var("AIRGLOW_INSTANCE_TAG").unwrap_or_else(|_| "preview".into())
        } else {
            "desktop".to_owned()
        };
        // SAFETY: geteuid has no preconditions or failure case.
        let uid = unsafe { libc::geteuid() };
        let name = format!(
            "io.github.Heavenlystorm.Airglow.{uid}.{}",
            tag.chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                .take(48)
                .collect::<String>()
        );
        Self::acquire_named(name.as_bytes(), Activation::for_launch(launch))
    }

    fn acquire_named(name: &[u8], action: Option<Activation>) -> SingleInstanceResult {
        let addr = SocketAddr::from_abstract_name(name).expect("bounded activation socket name");
        match UnixDatagram::bind_addr(&addr) {
            Ok(socket) => SingleInstanceResult::Primary(Self {
                socket,
                requested: Arc::new(Mutex::new(None)),
                stopping: Arc::new(AtomicBool::new(false)),
                watcher: None,
            }),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                if let Some(action) = action
                    && let Ok(client) = UnixDatagram::unbound()
                {
                    let _ = client.set_nonblocking(true);
                    let _ = client.send_to_addr(action.packet(), &addr);
                }
                SingleInstanceResult::AlreadyRunning
            }
            Err(error) => {
                // Starting two hardware workers is unsafe. Fail closed if session
                // isolation prevents us from acquiring the guard.
                eprintln!("Airglow could not reserve its activation socket: {error}");
                SingleInstanceResult::AlreadyRunning
            }
        }
    }

    pub fn start_show_watcher(&mut self, wake: Wake) {
        if self.watcher.is_some() {
            return;
        }
        let Ok(socket) = self.socket.try_clone() else {
            return;
        };
        let requested = self.requested.clone();
        let stopping = self.stopping.clone();
        self.watcher = thread::Builder::new()
            .name("airglow-activate".into())
            .spawn(move || {
                // Leave room beyond the longest valid packet, so truncation
                // cannot turn a longer message into an allowed action.
                let mut buf = [0; b"setup-guide".len() + 1];
                while !stopping.load(Ordering::Acquire) {
                    match socket.recv(&mut buf) {
                        Ok(n) => {
                            let Some(action) = Activation::decode(&buf[..n]) else {
                                continue;
                            };
                            let mut pending = requested.lock().unwrap_or_else(|e| e.into_inner());
                            let notify = pending.is_none();
                            // Coalesce duplicate launches without letting a
                            // simple reveal erase a pending navigation request.
                            if notify || action != Activation::Show {
                                *pending = Some(action);
                            }
                            drop(pending);
                            if notify {
                                wake();
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            })
            .ok();
    }

    pub(crate) fn poll_activation(&self) -> Option<Activation> {
        self.requested
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        if let Some(worker) = self.watcher.take() {
            let _ = self.socket.shutdown(std::net::Shutdown::Read);
            let _ = worker.join();
        }
    }
}

type EventQueue = Arc<Mutex<Vec<PowerSessionEvent>>>;
type Acknowledgement = Arc<Mutex<Option<oneshot::Sender<()>>>>;

fn publish(events: &EventQueue, event: PowerSessionEvent, wake: &Wake) {
    {
        let mut pending = events.lock().unwrap_or_else(|e| e.into_inner());
        if pending.last() == Some(&event) || pending.contains(&PowerSessionEvent::Shutdown) {
            return;
        }
        if pending.len() >= 16 {
            pending.remove(0);
        }
        pending.push(event);
    }
    wake();
}

async fn delay_lock(manager: &zbus::Proxy<'_>) -> Option<zbus::zvariant::OwnedFd> {
    // logind may be absent or decline the request. Never ask for a blocking
    // inhibitor or prompt for elevation. Without the FD the event is best effort.
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        manager.call(
            "Inhibit",
            &(
                "sleep:shutdown",
                "Airglow",
                "Return fan control before sleep",
                "delay",
            ),
        ),
    )
    .await
    .ok()?
    .ok()
}

async fn handover(
    event: PowerSessionEvent,
    events: &EventQueue,
    wake: &Wake,
    pending: &Acknowledgement,
    lock: &mut Option<zbus::zvariant::OwnedFd>,
) {
    let (tx, rx) = oneshot::channel();
    *pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    publish(events, event, wake);
    if lock.is_some() {
        let _ = tokio::time::timeout(std::time::Duration::from_millis(650), rx).await;
    }
    // The FD is the inhibitor. Release it even when the renderer is stalled.
    drop(lock.take());
    pending.lock().unwrap_or_else(|e| e.into_inner()).take();
}

async fn logind(events: EventQueue, wake: Wake, pending: Acknowledgement) -> zbus::Result<()> {
    let bus = zbus::Connection::system().await?;
    let manager = zbus::Proxy::new(
        &bus,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await?;
    let mut sleep = manager.receive_signal("PrepareForSleep").await?;
    let mut shutdown = manager.receive_signal("PrepareForShutdown").await?;
    let mut lock = delay_lock(&manager).await;
    loop {
        tokio::select! {
            msg = sleep.next() => {
                let Some(msg) = msg else { break; };
                if let Ok(entering) = msg.body().deserialize::<bool>() {
                    if entering {
                        handover(PowerSessionEvent::Suspend, &events, &wake, &pending, &mut lock).await;
                    } else {
                        publish(&events, PowerSessionEvent::Resume, &wake);
                        if lock.is_none() {
                            lock = delay_lock(&manager).await;
                        }
                    }
                }
            }
            msg = shutdown.next() => {
                let Some(msg) = msg else { break; };
                if msg.body().deserialize::<bool>().is_ok_and(|value| value) {
                    handover(PowerSessionEvent::Shutdown, &events, &wake, &pending, &mut lock).await;
                    break;
                }
            }
        }
    }
    Ok(())
}

pub struct PowerSessionMonitor {
    events: EventQueue,
    pending: Acknowledgement,
    stop: Option<oneshot::Sender<()>>,
    worker: Option<JoinHandle<()>>,
}

impl PowerSessionMonitor {
    pub fn start_with_wakeup(wake: Wake) -> Self {
        Self::start_with_registration(wake, || {
            use tokio::signal::unix::{SignalKind, signal};
            let mut term = signal(SignalKind::terminate())?;
            let mut interrupt = signal(SignalKind::interrupt())?;
            Ok(async move {
                tokio::select! {
                    _ = term.recv() => {},
                    _ = interrupt.recv() => {},
                }
            })
        })
    }

    fn start_with_registration<F: std::future::Future<Output = ()> + 'static>(
        wake: Wake,
        register: impl FnOnce() -> io::Result<F> + Send + 'static,
    ) -> Self {
        let events = EventQueue::default();
        let queue = events.clone();
        let pending = Acknowledgement::default();
        let ack = pending.clone();
        let (stop, closed) = oneshot::channel();
        let (ready, registered) = std::sync::mpsc::channel();
        let worker = thread::Builder::new()
            .name("airglow-session".into())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                runtime.block_on(async move {
                    // signal() installs the listeners synchronously inside this
                    // runtime. Notify startup before any D-Bus connection attempt.
                    let signals = register();
                    let _ = ready.send(signals.is_ok());
                    // A missing system bus is common on desktops without logind.
                    // Keep handling termination signals even when logind is absent.
                    if !cfg!(test) && !airglow_core::engine::hardware_output_disabled() {
                        tokio::spawn(logind(queue.clone(), wake.clone(), ack));
                    }
                    let Ok(termination) = signals else {
                        // Keep logind coverage if the OS declined signal registration.
                        let _ = closed.await;
                        return;
                    };
                    tokio::select! {
                        _ = closed => {},
                        _ = termination => publish(&queue, PowerSessionEvent::Shutdown, &wake),
                    }
                });
            })
            .ok();
        if registered.recv_timeout(std::time::Duration::from_millis(250)) != Ok(true) {
            eprintln!("Airglow could not confirm Linux termination handlers before startup.");
        }
        Self {
            events,
            pending,
            stop: Some(stop),
            worker,
        }
    }

    pub fn poll_events(&self) -> Vec<PowerSessionEvent> {
        std::mem::take(&mut *self.events.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn notify_handled(&self) {
        if let Some(tx) = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = tx.send(());
        }
    }
}

impl Drop for PowerSessionMonitor {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn activation_is_queued_until_boot_and_released_on_exit() {
        let key = format!("airglow-test-{}", std::process::id());
        let acquire = |action| SingleInstanceGuard::acquire_named(key.as_bytes(), action);
        let SingleInstanceResult::Primary(mut guard) = acquire(None) else {
            panic!("failed to bind");
        };
        assert!(matches!(
            acquire(None),
            SingleInstanceResult::AlreadyRunning
        ));
        assert!(matches!(
            acquire(Some(Activation::Arrange)),
            SingleInstanceResult::AlreadyRunning
        ));
        let (tx, rx) = std::sync::mpsc::channel();
        guard.start_show_watcher(Arc::new(move || {
            let _ = tx.send(());
        }));
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(guard.poll_activation(), Some(Activation::Arrange));
        assert_eq!(guard.poll_activation(), None);
        for action in [Activation::SetupGuide, Activation::Show] {
            assert!(matches!(
                acquire(Some(action)),
                SingleInstanceResult::AlreadyRunning
            ));
            rx.recv_timeout(Duration::from_secs(2)).unwrap();
            assert_eq!(guard.poll_activation(), Some(action));
        }
        drop(guard);
        assert!(matches!(acquire(None), SingleInstanceResult::Primary(_)));
    }

    #[test]
    fn secondary_launch_forwards_only_known_navigation_actions() {
        let request =
            |arg: &str| Activation::for_launch(&crate::parse_launch_flags_from([arg.to_owned()]));
        assert_eq!(request("--background"), None);
        assert_eq!(request("--other"), Some(Activation::Show));
        assert!(matches!(
            request("--arrange").and_then(Activation::navigation),
            Some(crate::Message::OpenPcLayout)
        ));
        assert!(matches!(
            request("--setup-guide").and_then(Activation::navigation),
            Some(crate::Message::OpenSetupGuide(crate::SetupGoal::Lighting))
        ));
        for packet in [
            b"".as_slice(),
            b"show\0",
            b"setup-guide!",
            b"quit",
            b"arrange --extra",
        ] {
            assert_eq!(Activation::decode(packet), None);
        }
    }

    #[test]
    fn termination_is_armed_before_startup_and_queued_until_the_first_poll() {
        let armed = Arc::new(AtomicBool::new(false));
        let listener = Arc::clone(&armed);
        let (terminate, signal) = oneshot::channel::<()>();
        let (wake, woken) = std::sync::mpsc::channel();
        let monitor = PowerSessionMonitor::start_with_registration(
            Arc::new(move || {
                let _ = wake.send(());
            }),
            move || {
                listener.store(true, Ordering::Release);
                Ok(async move {
                    let _ = signal.await;
                })
            },
        );
        assert!(armed.load(Ordering::Acquire));
        // Simulate SIGTERM while background startup is checking the tray.
        // No real process signals or desktop services are involved.
        terminate.send(()).unwrap();
        woken.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(monitor.poll_events(), [PowerSessionEvent::Shutdown]);
        assert!(monitor.poll_events().is_empty());
    }

    #[test]
    fn suspend_holds_the_delay_fd_until_the_engine_acknowledges() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            let events = EventQueue::default();
            let pending = Acknowledgement::default();
            let (mut reader, writer) = std::os::unix::net::UnixStream::pair().unwrap();
            reader.set_nonblocking(true).unwrap();
            let fd: std::os::fd::OwnedFd = writer.into();
            let mut lock = Some(zbus::zvariant::OwnedFd::from(fd));
            let wake: Wake = Arc::new(|| {});
            let ack = async {
                use std::io::Read;
                while pending.lock().unwrap().is_none() {
                    tokio::task::yield_now().await;
                }
                assert_eq!(
                    reader.read(&mut [0]).unwrap_err().kind(),
                    io::ErrorKind::WouldBlock
                );
                pending.lock().unwrap().take().unwrap().send(()).unwrap();
            };
            tokio::join!(
                handover(
                    PowerSessionEvent::Suspend,
                    &events,
                    &wake,
                    &pending,
                    &mut lock
                ),
                ack
            );
            assert!(lock.is_none());
            assert_eq!(std::io::Read::read(&mut reader, &mut [0]).unwrap(), 0);
            assert_eq!(*events.lock().unwrap(), [PowerSessionEvent::Suspend]);
        });
    }

    #[test]
    fn power_queue_coalesces_repeats_and_preserves_shutdown() {
        let events = EventQueue::default();
        let wake: Wake = Arc::new(|| {});
        use PowerSessionEvent::*;
        for e in [Suspend, Suspend, Resume, Shutdown, Resume] {
            publish(&events, e, &wake);
        }
        assert_eq!(*events.lock().unwrap(), [Suspend, Resume, Shutdown]);
    }
}
