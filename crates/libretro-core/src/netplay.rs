//! Netpacket session and packet wrappers.
//!
//! Netplay callbacks combine event-like notifications with accept/reject
//! decisions, so they remain explicit `Core` trait methods while packet sending
//! is scoped through `NetpacketSession`.

use crate::{Core, raw};
use std::cell::Cell;
use std::ffi::CString;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};

/// The generation of the session the frontend started last and has not
/// stopped, or [`NO_ACTIVE_SESSION`].
///
/// Process-wide like the wrapper state: a frontend runs one netplay session
/// for the loaded core at a time.
static ACTIVE_SESSION_GENERATION: AtomicU64 = AtomicU64::new(NO_ACTIVE_SESSION);

/// The last generation handed to a session.
static LAST_SESSION_GENERATION: AtomicU64 = AtomicU64::new(NO_ACTIVE_SESSION);

/// The generation value that no session carries.
const NO_ACTIVE_SESSION: u64 = 0;

/// Makes a new session generation the active one and returns it, called when
/// the frontend starts a session. The previous session, if any, stops being
/// active.
pub(crate) fn begin_session() -> u64 {
    // Starts at 1, so no session carries NO_ACTIVE_SESSION; a u64 counter
    // does not wrap in practice.
    let generation = LAST_SESSION_GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    ACTIVE_SESSION_GENERATION.store(generation, Ordering::SeqCst);
    generation
}

/// Leaves no session active, called when the frontend stops the session or
/// deinitialises the core.
pub(crate) fn end_session() {
    ACTIVE_SESSION_GENERATION.store(NO_ACTIVE_SESSION, Ordering::SeqCst);
}

thread_local! {
    /// The core waiting in the frontend's poll on this thread, set by
    /// [`NetpacketSession::poll_receive`] for the duration of the frontend
    /// call. A callback the frontend makes during the poll takes it out while
    /// it runs the core and puts it back afterwards.
    static POLL_TARGET: Cell<Option<*mut dyn Core>> = const { Cell::new(None) };

    /// How many `Core::netpacket_receive` calls are running on this thread.
    static RECEIVE_DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// Puts back the poll target a callback or a poll replaced, also on unwind.
struct RestorePollTarget(Option<*mut dyn Core>);

impl Drop for RestorePollTarget {
    fn drop(&mut self) {
        POLL_TARGET.set(self.0);
    }
}

/// Marks a `Core::netpacket_receive` call as running on this thread until
/// dropped, including when it unwinds.
struct ReceiveMark;

impl ReceiveMark {
    fn enter() -> Self {
        RECEIVE_DEPTH.set(RECEIVE_DEPTH.get() + 1);
        Self
    }
}

impl Drop for ReceiveMark {
    fn drop(&mut self) {
        RECEIVE_DEPTH.set(RECEIVE_DEPTH.get() - 1);
    }
}

/// A notification from the frontend that the core does not answer.
#[derive(Clone, Copy, Debug)]
pub(crate) enum NetpacketNotification<'a> {
    Receive(Netpacket<'a>),
    Stop,
    Disconnected(NetplayClientId),
}

impl NetpacketNotification<'_> {
    pub(crate) const fn callback_name(self) -> &'static str {
        match self {
            Self::Receive(_) => "netpacket_receive",
            Self::Stop => "netpacket_stop",
            Self::Disconnected(_) => "netpacket_disconnected",
        }
    }

    /// Calls the matching `Core` method.
    pub(crate) fn dispatch(self, core: &mut dyn Core) {
        match self {
            Self::Receive(packet) => {
                let _receiving = ReceiveMark::enter();
                core.netpacket_receive(packet);
            }
            Self::Stop => core.netpacket_stop(),
            Self::Disconnected(client_id) => core.netpacket_disconnected(client_id),
        }
    }
}

/// Runs `f` on the core that is waiting in `NetpacketSession::poll_receive`
/// on this thread, or returns `None` without running it when no poll is in
/// progress here.
///
/// The state stays locked by the callback that polled, so the core is reached
/// without locking and the packet without a copy. A panic is contained and
/// answered with `fallback`; it is written to stderr because the frontend log
/// callback lives in the locked state.
pub(crate) fn dispatch_during_poll<T>(
    callback_name: &'static str,
    fallback: T,
    f: impl FnOnce(&mut dyn Core) -> T,
) -> Option<T> {
    let target = POLL_TARGET.take()?;
    let _restore = RestorePollTarget(Some(target));
    // SAFETY: `target` was made from the `&mut dyn Core` that
    // `poll_receive` holds on this thread while the frontend's poll, which
    // made this callback, runs. `poll_receive` does not use that borrow until
    // the poll returns. The target is taken out of POLL_TARGET before this
    // reborrow and put back only after the core call, so a callback the core
    // causes from inside `f` finds no target and never forms a second `&mut`.
    let core = unsafe { &mut *target };
    match catch_unwind(AssertUnwindSafe(|| f(&mut *core))) {
        Ok(value) => Some(value),
        Err(payload) => {
            let _ = writeln!(
                std::io::stderr(),
                "libretro wrapper: panic escaped core {callback_name} callback: {}",
                crate::panic_payload_message(&*payload)
            );
            Some(fallback)
        }
    }
}

/// A multiplayer session the frontend started with `Core::netpacket_start`.
///
/// The session holds the frontend's `send` and `poll_receive` functions.
/// libretro makes them valid only until the frontend stops the session, so
/// once `Core::netpacket_stop` is on its way (or the core is deinitialised,
/// or the frontend starts a new session) the session is no longer active:
/// [`send`](Self::send) and [`flush`](Self::flush) do nothing and
/// [`poll_receive`](Self::poll_receive) returns `false`, and a core never
/// calls a function the frontend has invalidated. [`is_active`](Self::is_active)
/// tells which case applies.
///
/// libretro allows these calls only on the frontend's thread, from
/// `Core::run` or from one of the `Core::netpacket_*` callbacks.
#[derive(Clone, Copy, Debug)]
pub struct NetpacketSession {
    client_id: NetplayClientId,
    generation: u64,
    send: raw::retro_netpacket_send_t,
    poll_receive: raw::retro_netpacket_poll_receive_t,
}

impl NetpacketSession {
    /// Builds the session for `generation`, or `None` when the frontend gave
    /// no `send` function.
    pub(crate) const fn new(
        client_id: NetplayClientId,
        generation: u64,
        send: raw::retro_netpacket_send_t,
        poll_receive: raw::retro_netpacket_poll_receive_t,
    ) -> Option<Self> {
        if send.is_some() {
            Some(Self {
                client_id,
                generation,
                send,
                poll_receive,
            })
        } else {
            None
        }
    }

    /// The local player's client id: 0 for the host, greater than 0 for a
    /// client connected to a host.
    pub const fn client_id(self) -> NetplayClientId {
        self.client_id
    }

    /// Whether the frontend gave a `poll_receive` function, so
    /// [`poll_receive`](Self::poll_receive) can read packets before the end of
    /// the frame.
    pub const fn can_poll_receive(self) -> bool {
        self.poll_receive.is_some()
    }

    /// Whether this is the session the frontend is running: it has not been
    /// stopped, the core has not been deinitialised, and no newer session has
    /// started. An inactive session sends nothing and polls nothing.
    pub fn is_active(self) -> bool {
        self.generation != NO_ACTIVE_SESSION
            && ACTIVE_SESSION_GENERATION.load(Ordering::SeqCst) == self.generation
    }

    /// Sends `data` to `target`, or does nothing when the session is no longer
    /// active.
    pub fn send(self, target: NetpacketTarget, flags: NetpacketFlags, data: &[u8]) {
        let Some(send) = self.send else {
            return;
        };
        if !self.is_active() {
            return;
        }
        let data_ptr = if data.is_empty() {
            ptr::null()
        } else {
            data.as_ptr().cast()
        };
        unsafe { send(flags.as_raw(), data_ptr, data.len(), target.as_raw()) };
    }

    /// Sends the packets queued so far without waiting for the end of the
    /// frame, or does nothing when the session is no longer active.
    pub fn flush(self, target: NetpacketTarget) {
        self.send(
            target,
            NetpacketFlags::reliable().with_flush_hint(true),
            &[],
        );
    }

    /// Reads the packets that have arrived without waiting for the end of the
    /// frame, delivering them to `core` before this returns.
    ///
    /// Pass the core itself: `session.poll_receive(self)` from `Core::run` or
    /// from a `Core::netpacket_*` callback. While the frontend polls, it calls
    /// `core.netpacket_receive` for each packet it reads, and it may call
    /// `core.netpacket_disconnected`, `core.netpacket_connected` or
    /// `core.netpacket_stop` as well. These calls reach `core` directly, in
    /// the order the frontend makes them. A callback that calls `poll_receive`
    /// itself can therefore be entered again before it returns.
    ///
    /// Returns `true` when the frontend was polled, and `false` without
    /// calling the frontend when:
    ///
    /// - the frontend gave no `poll_receive` function
    ///   ([`can_poll_receive`](Self::can_poll_receive));
    /// - the session is no longer active, for example because a stop arrived
    ///   during an earlier poll ([`is_active`](Self::is_active));
    /// - it is called from a thread that is not running a core callback, which
    ///   libretro does not allow;
    /// - it is called from inside `Core::netpacket_receive`: the frontend
    ///   reads every packet into one buffer, so polling there would overwrite
    ///   the packet being handled.
    ///
    /// The last two cases are reported on stderr.
    ///
    /// A blocking read polls in a loop until the expected packet arrives, and
    /// must give up after a short while and stop when the session ends, so a
    /// connection problem does not freeze the frontend. Flushing outgoing
    /// packets first ([`flush`](Self::flush)) lets the peer answer sooner.
    pub fn poll_receive(self, core: &mut dyn Core) -> bool {
        let Some(poll_receive) = self.poll_receive else {
            return false;
        };
        if !self.is_active() {
            return false;
        }
        if !crate::thread_holds_wrapper_state() {
            let _ = writeln!(
                std::io::stderr(),
                "libretro wrapper: NetpacketSession::poll_receive was called on a thread that \
                 is not running a core callback; skipped the poll (libretro allows it only \
                 from retro_run or a netpacket callback, on the frontend's thread)"
            );
            return false;
        }
        if RECEIVE_DEPTH.get() > 0 {
            let _ = writeln!(
                std::io::stderr(),
                "libretro wrapper: NetpacketSession::poll_receive was called from \
                 Core::netpacket_receive; skipped the poll, which would let the frontend \
                 overwrite the packet being received"
            );
            return false;
        }
        let target: *mut dyn Core = core;
        let _restore = RestorePollTarget(POLL_TARGET.replace(Some(target)));
        // SAFETY: the function comes from the frontend's start callback and
        // stays valid while the session is active, checked above. Callbacks
        // it makes on this thread reach `core` through POLL_TARGET.
        unsafe { poll_receive() };
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Netpacket<'a> {
    pub client_id: NetplayClientId,
    pub data: &'a [u8],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NetplayClientId(u16);

impl NetplayClientId {
    pub const fn new(id: u16) -> Self {
        Self(id)
    }

    pub const fn host() -> Self {
        Self(0)
    }

    pub const fn as_raw(self) -> u16 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NetpacketTarget {
    Client(NetplayClientId),
    Broadcast,
}

impl NetpacketTarget {
    pub const fn as_raw(self) -> u16 {
        match self {
            Self::Client(client) => client.as_raw(),
            Self::Broadcast => raw::RETRO_NETPACKET_BROADCAST,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum NetpacketDelivery {
    #[default]
    Unreliable,
    Reliable,
    Unsequenced,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NetpacketFlags {
    delivery: NetpacketDelivery,
    flush: bool,
}

pub(crate) struct NetpacketInterfaceStorage {
    _protocol_version: Option<CString>,
    pub(crate) raw: raw::retro_netpacket_callback,
}

impl NetpacketInterfaceStorage {
    pub(crate) fn new(protocol_version: Option<&str>) -> Self {
        let protocol_version = protocol_version.map(crate::sanitize_cstring);
        let protocol_version_ptr = protocol_version
            .as_ref()
            .map(|version| version.as_ptr())
            .unwrap_or(ptr::null());
        Self {
            _protocol_version: protocol_version,
            raw: raw::retro_netpacket_callback {
                start: Some(crate::netpacket_start_trampoline),
                receive: Some(crate::netpacket_receive_trampoline),
                stop: Some(crate::netpacket_stop_trampoline),
                poll: Some(crate::netpacket_poll_trampoline),
                connected: Some(crate::netpacket_connected_trampoline),
                disconnected: Some(crate::netpacket_disconnected_trampoline),
                protocol_version: protocol_version_ptr,
            },
        }
    }
}

impl NetpacketFlags {
    pub const fn unreliable() -> Self {
        Self {
            delivery: NetpacketDelivery::Unreliable,
            flush: false,
        }
    }

    pub const fn reliable() -> Self {
        Self {
            delivery: NetpacketDelivery::Reliable,
            flush: false,
        }
    }

    pub const fn unsequenced() -> Self {
        Self {
            delivery: NetpacketDelivery::Unsequenced,
            flush: false,
        }
    }

    pub const fn with_flush_hint(mut self, flush: bool) -> Self {
        self.flush = flush;
        self
    }

    pub const fn delivery(self) -> NetpacketDelivery {
        self.delivery
    }

    pub const fn flush_hint(self) -> bool {
        self.flush
    }

    pub const fn as_raw(self) -> i32 {
        let delivery = match self.delivery {
            NetpacketDelivery::Unreliable => raw::RETRO_NETPACKET_UNRELIABLE,
            NetpacketDelivery::Reliable => raw::RETRO_NETPACKET_RELIABLE,
            NetpacketDelivery::Unsequenced => raw::RETRO_NETPACKET_UNSEQUENCED,
        };
        if self.flush {
            delivery | raw::RETRO_NETPACKET_FLUSH_HINT
        } else {
            delivery
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netpacket_flags_encode_valid_delivery_modes() {
        assert_eq!(NetpacketFlags::unreliable().as_raw(), 0);
        assert_eq!(
            NetpacketFlags::reliable().with_flush_hint(true).as_raw(),
            raw::RETRO_NETPACKET_RELIABLE | raw::RETRO_NETPACKET_FLUSH_HINT
        );
        assert_eq!(
            NetpacketFlags::unsequenced().as_raw(),
            raw::RETRO_NETPACKET_UNSEQUENCED
        );
    }

    #[test]
    fn netpacket_target_preserves_broadcast_constant() {
        assert_eq!(
            NetpacketTarget::Broadcast.as_raw(),
            raw::RETRO_NETPACKET_BROADCAST
        );
        assert_eq!(NetpacketTarget::Client(NetplayClientId::new(7)).as_raw(), 7);
    }

    struct IdleCore;

    impl Core for IdleCore {
        fn system_info(&self) -> crate::SystemInfo {
            crate::SystemInfo::new("idle-netpacket-core", "0.0.0")
        }

        fn av_info(&self) -> crate::SystemAvInfo {
            crate::SystemAvInfo::default()
        }

        fn run(&mut self, _runtime: &mut crate::Runtime<'_>) {}
    }

    #[test]
    fn netpacket_session_sends_and_flushes_with_typed_targets() {
        use std::sync::atomic::AtomicUsize;

        static SENDS: AtomicUsize = AtomicUsize::new(0);

        unsafe extern "C" fn capture_send(
            flags: i32,
            buf: *const std::ffi::c_void,
            len: usize,
            client_id: u16,
        ) {
            assert_eq!(
                flags,
                raw::RETRO_NETPACKET_RELIABLE | raw::RETRO_NETPACKET_FLUSH_HINT
            );
            assert!(buf.is_null());
            assert_eq!(len, 0);
            assert_eq!(client_id, 7);
            SENDS.fetch_add(1, Ordering::SeqCst);
        }

        // The active session is process-wide, shared with the wrapper tests.
        let _guard = crate::tests::serial_test_guard();
        SENDS.store(0, Ordering::SeqCst);
        let session = NetpacketSession::new(
            NetplayClientId::host(),
            begin_session(),
            Some(capture_send),
            None,
        )
        .expect("send callback should create session");
        assert!(session.is_active());
        session.flush(NetpacketTarget::Client(NetplayClientId::new(7)));
        // No poll_receive function: false without calling anything.
        assert!(!session.poll_receive(&mut IdleCore));
        assert_eq!(SENDS.load(Ordering::SeqCst), 1);

        end_session();
        assert!(!session.is_active());
        session.flush(NetpacketTarget::Client(NetplayClientId::new(7)));
        assert_eq!(SENDS.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_new_session_replaces_the_previous_one() {
        unsafe extern "C" fn ignore_send(
            _flags: i32,
            _buf: *const std::ffi::c_void,
            _len: usize,
            _client_id: u16,
        ) {
        }

        let _guard = crate::tests::serial_test_guard();
        let first = NetpacketSession::new(
            NetplayClientId::host(),
            begin_session(),
            Some(ignore_send),
            None,
        )
        .expect("send callback should create session");
        let second = NetpacketSession::new(
            NetplayClientId::host(),
            begin_session(),
            Some(ignore_send),
            None,
        )
        .expect("send callback should create session");
        assert!(!first.is_active());
        assert!(second.is_active());
        end_session();
        assert!(!second.is_active());
    }
}
