//! Links between the consoles a frontend runs together: cables, infrared,
//! radios and shared networks.
//!
//! The frontend arbitrates emulated time and moves payloads; the wire
//! protocol stays in the cores. Each port counts ticks of a clock of its
//! own. In each advance a core publishes the port's local tick, where it is
//! now, and its promise, the tick before which it will send nothing there.
//! It gets back the port's grant: how far it may run.
//!
//! Each `run` holds, in order:
//!
//! 1. The frame-start advance of every attached port, at the tick it stands
//!    at, before the core emulates anything.
//! 2. The advances the core makes as it runs. It never emulates past a
//!    grant, except to finish an instruction.
//! 3. The frame-end publish: an advance of every attached port with its
//!    frame-end tick as both `local_tick` and `request_tick`. It returns at
//!    once.
//!
//! A core with more than one attached port makes each of these with one
//! [`LinkInterface::advance_multi`] over all of them. After every advance it
//! receives until nothing is left, and applies each message at its landing
//! tick. Nothing it does on a link may depend on host time. Its savestates
//! hold its link driver's state; `unserialize` neither resets that driver
//! nor detaches a port attached both before and after.

use std::ffi::{CStr, c_char, c_void};
use std::io::Write;
use std::num::{NonZeroU8, NonZeroU64};
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicUsize, Ordering};

use enumflags2::{BitFlags, bitflags};

use crate::{Environment, raw};

/// Bumped at every `retro_deinit`, which ends the frontend's link functions
/// and port handles.
static GENERATION: AtomicUsize = AtomicUsize::new(0);

fn generation() -> usize {
    GENERATION.load(Ordering::Relaxed)
}

/// Refuses the link interfaces and ports handed out so far.
pub(crate) fn end_link_interfaces() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// Names an emulated wire protocol: the system, a hyphen and the port, in
/// lowercase. Ports of different protocols never join.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LinkProtocol(&'static CStr);

impl LinkProtocol {
    pub const ETHERNET: Self = Self(raw::RETRO_LINK_PROTOCOL_ETHERNET);
    pub const GB_SIO: Self = Self(raw::RETRO_LINK_PROTOCOL_GB_SIO);
    pub const GBA_JOY: Self = Self(raw::RETRO_LINK_PROTOCOL_GBA_JOY);
    pub const GBA_SIO: Self = Self(raw::RETRO_LINK_PROTOCOL_GBA_SIO);
    pub const GBC_IR: Self = Self(raw::RETRO_LINK_PROTOCOL_GBC_IR);
    pub const GG_EXT: Self = Self(raw::RETRO_LINK_PROTOCOL_GG_EXT);
    pub const JAG_UART: Self = Self(raw::RETRO_LINK_PROTOCOL_JAG_UART);
    pub const LYNX_COMLYNX: Self = Self(raw::RETRO_LINK_PROTOCOL_LYNX_COMLYNX);
    pub const NGP_SIO: Self = Self(raw::RETRO_LINK_PROTOCOL_NGP_SIO);
    pub const PS2_ILINK_1394: Self = Self(raw::RETRO_LINK_PROTOCOL_PS2_ILINK_1394);
    pub const PSX_SIO: Self = Self(raw::RETRO_LINK_PROTOCOL_PSX_SIO);
    pub const SATURN_SCI: Self = Self(raw::RETRO_LINK_PROTOCOL_SATURN_SCI);
    pub const VB_COMM: Self = Self(raw::RETRO_LINK_PROTOCOL_VB_COMM);
    pub const VMU_SIO: Self = Self(raw::RETRO_LINK_PROTOCOL_VMU_SIO);
    pub const WS_SIO: Self = Self(raw::RETRO_LINK_PROTOCOL_WS_SIO);

    /// A protocol libretro.h does not name. The first core to ship an id
    /// defines its payloads; a change to them takes a new id.
    pub const fn new(id: &'static CStr) -> Self {
        Self(id)
    }

    pub const fn id(self) -> &'static CStr {
        self.0
    }
}

#[bitflags]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LinkPortFlag {
    /// On a medium every console shares, such as a radio or an Ethernet hub:
    /// ports of one protocol that set it hear each other with no cabling
    /// step. A radio switched off detaches its port.
    SharedMedium = raw::RETRO_LINK_PORT_SHARED_MEDIUM,
}

pub type LinkPortFlags = BitFlags<LinkPortFlag>;

/// One of the core's ports, told to the frontend before it attaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LinkPortInfo {
    /// The core's port number, as [`LinkInterface::attach`] takes it.
    pub port: u32,
    pub protocol: LinkProtocol,
    /// A name for the frontend's menus.
    pub description: Option<&'static CStr>,
    /// Ticks of the port's clock per second of emulated time.
    pub clock_rate: NonZeroU64,
    /// The most ports a bus of this kind joins, this one included: 2 for a
    /// cable with two plugs, 1 for a port that joins none. `None` for 255,
    /// the most any bus joins.
    pub max_ports: Option<NonZeroU8>,
    pub flags: LinkPortFlags,
    /// A hint: the quiet span, in ticks, after which the frontend may take
    /// the bus as idle and hold a console. `None` for the frontend's
    /// default.
    pub idle_ticks: Option<NonZeroU64>,
}

impl LinkPortInfo {
    /// A port with no description, no limit on its bus and no flags.
    pub const fn new(port: u32, protocol: LinkProtocol, clock_rate: NonZeroU64) -> Self {
        Self {
            port,
            protocol,
            description: None,
            clock_rate,
            max_ports: None,
            flags: LinkPortFlags::EMPTY,
            idle_ticks: None,
        }
    }

    fn as_raw(&self) -> raw::retro_link_port_info {
        raw::retro_link_port_info {
            port: self.port,
            protocol_id: self.protocol.id().as_ptr(),
            desc: self.description.map_or(ptr::null(), CStr::as_ptr),
            clock_rate: self.clock_rate.get(),
            max_ports: self.max_ports.map_or(0, |max| max.get().into()),
            flags: self.flags.bits(),
            idle_ticks: self.idle_ticks.map_or(0, NonZeroU64::get),
        }
    }
}

/// An attached port. Attaching a port number again gives the same handle,
/// which stays valid while detached, until the core is deinitialised.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LinkPort {
    handle: NonNull<raw::retro_link_port_t>,
    generation: usize,
}

// SAFETY: An opaque token the wrapper never dereferences. The frontend's
// functions take it only on the thread that runs the core.
unsafe impl Send for LinkPort {}
// SAFETY: As for `Send`.
unsafe impl Sync for LinkPort {}

impl LinkPort {
    /// The handle, or null, which the frontend answers as a port that is not
    /// attached, once the core has been deinitialised.
    fn as_raw(self) -> *mut raw::retro_link_port_t {
        if self.generation == generation() {
            self.handle.as_ptr()
        } else {
            ptr::null_mut()
        }
    }
}

/// Where a port stands on its bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LinkPeers {
    /// This port's index, fixed while the membership it sees is unchanged.
    pub index: u8,
    /// The ports on the bus, this one included.
    pub count: u8,
}

/// The receiver of a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LinkTarget {
    /// The port at this index on the bus, from 0 to 254.
    Peer(u8),
    /// Every other port on the bus.
    Broadcast,
}

impl LinkTarget {
    const fn as_raw(self) -> u32 {
        match self {
            // No port has index 255, which the header spends on broadcast.
            Self::Peer(u8::MAX) => u8::MAX as u32 + 1,
            Self::Peer(index) => index as u32,
            Self::Broadcast => raw::RETRO_LINK_BROADCAST,
        }
    }
}

/// Where a port stands and how far its core asks to run, in ticks of the
/// port's clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct LinkTicks {
    /// Where the core is now. An instruction finished past a grant or the
    /// frame-end tick counts as stopped there.
    pub local_tick: u64,
    /// The promise: the core will send nothing stamped before it. At least
    /// `local_tick`. The frontend ignores a lower promise than one published
    /// before.
    pub safe_tick: u64,
    /// How far the core asks to run, never past the promise or the frame-end
    /// tick. A request past either is granted as if it were the lower.
    pub request_tick: u64,
}

#[bitflags]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LinkWake {
    /// A grant since the last report made a message receivable.
    Message = raw::RETRO_LINK_WAKE_MESSAGE,
    /// The bus membership changed: read [`LinkInterface::peers`] again
    /// before asking to advance.
    Topology = raw::RETRO_LINK_WAKE_TOPOLOGY,
    /// The port is not attached, or the frontend released it, which it does
    /// to shut the link down or to bring every console to a frame edge:
    /// finish the frame.
    Detached = raw::RETRO_LINK_WAKE_DETACHED,
}

pub type LinkWakes = BitFlags<LinkWake>;

/// What an advance gave a port.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LinkGrant {
    /// How far the core may run on the port's clock. `None` when nothing
    /// bounds it: the port is not attached, cabled to nothing, or released.
    pub until: Option<u64>,
    /// What happened since the port's last advance.
    pub wakes: LinkWakes,
}

impl LinkGrant {
    /// The answer for a port that is not attached.
    fn detached() -> Self {
        Self {
            until: None,
            wakes: LinkWake::Detached.into(),
        }
    }

    fn from_raw(grant: u64, wake_flags: u32) -> Self {
        Self {
            until: (grant != raw::RETRO_LINK_UNBOUNDED).then_some(grant),
            wakes: LinkWakes::from_bits_truncate(wake_flags),
        }
    }
}

/// One port's entry in [`LinkInterface::advance_multi`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LinkWait {
    pub port: LinkPort,
    pub ticks: LinkTicks,
    grant: LinkGrant,
}

impl LinkWait {
    pub fn new(port: LinkPort, ticks: LinkTicks) -> Self {
        Self {
            port,
            ticks,
            grant: LinkGrant::detached(),
        }
    }

    /// What the last `advance_multi` gave the port; before one, the answer
    /// for a port that is not attached.
    pub const fn grant(&self) -> LinkGrant {
        self.grant
    }
}

/// A message taken off a port's queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LinkMessage<'a> {
    /// When it lands, on this port's clock: apply it there, not on receipt.
    pub landing_tick: u64,
    /// The sender's index on the bus.
    pub from: u8,
    pub payload: &'a [u8],
}

/// The next message on a port's queue, left there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LinkPending {
    pub landing_tick: u64,
    pub from: u8,
    /// The payload's length in bytes.
    pub len: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LinkRecvError {
    /// The next message needs a buffer this long. It stays queued.
    BufferTooSmall { needed: usize },
}

/// A sender's index, or 255, which names no port, from a frontend that
/// gives a larger one.
fn index_from_raw(index: u32) -> u8 {
    u8::try_from(index).unwrap_or(u8::MAX)
}

type Attach = unsafe extern "C" fn(u32, *const c_char, u64) -> *mut raw::retro_link_port_t;
type Detach = unsafe extern "C" fn(*mut raw::retro_link_port_t);
type Peers = unsafe extern "C" fn(*mut raw::retro_link_port_t, *mut u32) -> i32;
type SendMsg =
    unsafe extern "C" fn(*mut raw::retro_link_port_t, u64, u32, *const c_void, usize) -> bool;
type RecvMsg = unsafe extern "C" fn(
    *mut raw::retro_link_port_t,
    *mut u64,
    *mut u32,
    *mut c_void,
    *mut usize,
) -> bool;
type Advance = unsafe extern "C" fn(*mut raw::retro_link_port_t, u64, u64, u64, *mut u32) -> u64;
type AdvanceMulti = unsafe extern "C" fn(*const *mut raw::retro_link_wait, u32);
type Peek = unsafe extern "C" fn(
    *mut raw::retro_link_port_t,
    *mut u64,
    *mut u32,
    *mut usize,
) -> *const c_void;

/// Where libretro.h lets a core make a link call.
#[derive(Clone, Copy)]
enum Within {
    Run,
    /// `run`, or an entry point at a frame edge.
    FrameEdge,
}

/// Entries `advance_multi` keeps on the stack.
const INLINE_WAITS: usize = 8;

/// Asks for every report.
const ASK: u32 =
    raw::RETRO_LINK_WAKE_MESSAGE | raw::RETRO_LINK_WAKE_TOPOLOGY | raw::RETRO_LINK_WAKE_DETACHED;

/// The frontend's link bus for this core instance, valid until the core is
/// deinitialised.
///
/// Its functions reach the frontend only where libretro.h allows, on the
/// thread that runs the core: [`attach`](Self::attach),
/// [`detach`](Self::detach) and [`peers`](Self::peers) in `load_game`,
/// `run`, `reset`, `unserialize` and `unload_game`; the others in `run`
/// alone. Elsewhere, and once the core is deinitialised, each answers as for
/// a port that is not attached and reports the misuse on stderr.
///
/// The wrapper cannot answer `serialize` from inside an advance, so the
/// frontend saves the session only at frame edges.
#[derive(Clone, Copy, Debug)]
pub struct LinkInterface {
    version: u32,
    attach: Attach,
    detach: Detach,
    peers: Peers,
    send: SendMsg,
    recv: RecvMsg,
    advance: Advance,
    advance_multi: AdvanceMulti,
    peek: Peek,
    generation: usize,
}

impl LinkInterface {
    /// The most bytes one payload holds.
    pub const MAX_PAYLOAD: usize = raw::RETRO_LINK_MAX_PAYLOAD;

    pub const fn version(&self) -> u32 {
        self.version
    }

    /// Whether `call` may reach the frontend here. Reports it on stderr if
    /// not.
    fn allows(&self, call: &str, within: Within) -> bool {
        let allowed = self.generation == generation()
            && match crate::wrapper_state_holder() {
                Some("retro_run") => true,
                Some(
                    "retro_load_game"
                    | "retro_load_game_special"
                    | "retro_reset"
                    | "retro_unserialize"
                    | "retro_unload_game",
                ) => matches!(within, Within::FrameEdge),
                _ => false,
            };
        if !allowed {
            let place = match within {
                Within::Run => "run",
                Within::FrameEdge => "load_game, run, reset, unserialize or unload_game",
            };
            let _ = writeln!(
                std::io::stderr(),
                "libretro wrapper: LinkInterface::{call} was called outside {place} on the \
                 frontend's thread, or after deinit; answered as for a port that is not attached"
            );
        }
        allowed
    }

    /// Attaches one of the core's ports, which lets the frontend join it to
    /// a bus. In `run` it takes effect at a later frame edge, which the
    /// frontend records for replay; until then the port is cabled to
    /// nothing.
    ///
    /// `None` when the frontend cannot attach it, when the core's port list
    /// names no such port, or when the port is attached with another
    /// protocol or clock rate.
    pub fn attach(
        &self,
        port: u32,
        protocol: LinkProtocol,
        clock_rate: NonZeroU64,
    ) -> Option<LinkPort> {
        if !self.allows("attach", Within::FrameEdge) {
            return None;
        }
        // SAFETY: The frontend's function, where libretro.h allows it. The
        // protocol id is NUL-terminated and outlives the call.
        let handle = unsafe { (self.attach)(port, protocol.id().as_ptr(), clock_rate.get()) };
        Some(LinkPort {
            handle: NonNull::new(handle)?,
            generation: self.generation,
        })
    }

    /// Detaches a port, which leaves its bus. In `run` it takes effect at a
    /// later frame edge; until then it stays there as a silent member that
    /// bounds no peer. The core's own calls on it answer as for a port that
    /// is not attached at once.
    pub fn detach(&self, port: LinkPort) {
        if self.allows("detach", Within::FrameEdge) {
            // SAFETY: As in `attach`; the frontend answers null as a port
            // that is not attached.
            unsafe { (self.detach)(port.as_raw()) }
        }
    }

    /// The membership of the port's bus, which changes only at a frame edge
    /// of this console. `None` when the port is not attached or is cabled to
    /// nothing.
    pub fn peers(&self, port: LinkPort) -> Option<LinkPeers> {
        if !self.allows("peers", Within::FrameEdge) {
            return None;
        }
        let mut count = 0u32;
        // SAFETY: As in `detach`.
        let index = unsafe { (self.peers)(port.as_raw(), &mut count) };
        let (index, count) = (u8::try_from(index).ok()?, u8::try_from(count).ok()?);
        (index < count).then_some(LinkPeers { index, count })
    }

    /// Queues `payload` for the ports `to` names on the bus as this port
    /// sees it, stamped at `tick` on this port's clock: at or after its
    /// promise, which a lower stamp is raised to, and never below the
    /// `local_tick` of its latest advance. The frontend copies the payload.
    ///
    /// `false`, queueing nothing, when the port is not attached, the payload
    /// is longer than [`MAX_PAYLOAD`](Self::MAX_PAYLOAD), `to` names no other
    /// port, or the frontend is out of memory. A port cabled to nothing
    /// takes the message and drops it.
    pub fn send(&self, port: LinkPort, tick: u64, to: LinkTarget, payload: &[u8]) -> bool {
        if !self.allows("send", Within::Run) {
            return false;
        }
        // SAFETY: As in `detach`; the payload is readable for the call.
        unsafe {
            (self.send)(
                port.as_raw(),
                tick,
                to.as_raw(),
                payload.as_ptr().cast(),
                payload.len(),
            )
        }
    }

    /// Takes the next receivable message off the port's queue into `buf`.
    ///
    /// Messages come out ordered by landing tick, then by sender index, then
    /// in the order they were sent. One is receivable once its landing tick
    /// is below the port's grant: call this after every advance until it
    /// gives `Ok(None)`. A buffer of [`MAX_PAYLOAD`](Self::MAX_PAYLOAD) bytes
    /// takes any message.
    pub fn recv<'a>(
        &self,
        port: LinkPort,
        buf: &'a mut [u8],
    ) -> Result<Option<LinkMessage<'a>>, LinkRecvError> {
        if !self.allows("recv", Within::Run) {
            return Ok(None);
        }
        let (mut tick, mut from, mut len) = (0u64, 0u32, buf.len());
        // SAFETY: As in `detach`; `buf` is writable for `len` bytes.
        let took = unsafe {
            (self.recv)(
                port.as_raw(),
                &mut tick,
                &mut from,
                buf.as_mut_ptr().cast(),
                &mut len,
            )
        };
        if took {
            return Ok(Some(LinkMessage {
                landing_tick: tick,
                from: index_from_raw(from),
                payload: &buf[..len.min(buf.len())],
            }));
        }
        match len {
            0 => Ok(None),
            needed => Err(LinkRecvError::BufferTooSmall { needed }),
        }
    }

    /// Takes the next receivable message off the port's queue unread.
    /// `false` when none is receivable.
    pub fn discard(&self, port: LinkPort) -> bool {
        if !self.allows("discard", Within::Run) {
            return false;
        }
        // SAFETY: As in `detach`; null outputs ask for nothing back.
        unsafe {
            (self.recv)(
                port.as_raw(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        }
    }

    /// The next receivable message on the port's queue, left there.
    pub fn peek(&self, port: LinkPort) -> Option<LinkPending> {
        if !self.allows("peek", Within::Run) {
            return None;
        }
        let (mut tick, mut from, mut len) = (0u64, 0u32, 0usize);
        // SAFETY: As in `detach`. The payload pointer is not kept.
        let payload = unsafe { (self.peek)(port.as_raw(), &mut tick, &mut from, &mut len) };
        (!payload.is_null()).then_some(LinkPending {
            landing_tick: tick,
            from: index_from_raw(from),
            len,
        })
    }

    /// Publishes the port's ticks and waits until the request can be
    /// granted, which takes arbitrarily long in host time. Only a release
    /// returns sooner, with [`LinkWake::Detached`]. Meanwhile the frontend
    /// may run other consoles on this thread.
    ///
    /// For a core with one attached port. A core with more advances them
    /// together with [`advance_multi`](Self::advance_multi): waiting on one
    /// bus, it could not answer the consoles waiting for it on another.
    pub fn advance(&self, port: LinkPort, ticks: LinkTicks) -> LinkGrant {
        if !self.allows("advance", Within::Run) {
            return LinkGrant::detached();
        }
        let mut wake_flags = 0u32;
        // SAFETY: As in `detach`.
        let grant = unsafe {
            (self.advance)(
                port.as_raw(),
                ticks.local_tick,
                ticks.safe_tick,
                ticks.request_tick,
                &mut wake_flags,
            )
        };
        LinkGrant::from_raw(grant, wake_flags)
    }

    /// [`advance`](Self::advance) for every attached port at once, each
    /// listed once. No request is granted past the earliest promise among
    /// the entries. The core then runs as far as the least headroom among
    /// them, from `local_tick` to the grant; an entry granted no bound sets
    /// none.
    pub fn advance_multi(&self, waits: &mut [LinkWait]) {
        let count = u32::try_from(waits.len()).ok();
        let Some(count) = count.filter(|_| self.allows("advance_multi", Within::Run)) else {
            for wait in waits.iter_mut() {
                wait.grant = LinkGrant::detached();
            }
            return;
        };
        let mut inline_entries = [raw::retro_link_wait::default(); INLINE_WAITS];
        let mut heap_entries = Vec::new();
        let entries = if waits.len() <= INLINE_WAITS {
            &mut inline_entries[..waits.len()]
        } else {
            heap_entries.resize(waits.len(), raw::retro_link_wait::default());
            heap_entries.as_mut_slice()
        };
        for (entry, wait) in entries.iter_mut().zip(waits.iter()) {
            *entry = raw::retro_link_wait {
                handle: wait.port.as_raw(),
                local_tick: wait.ticks.local_tick,
                safe_tick: wait.ticks.safe_tick,
                request_tick: wait.ticks.request_tick,
                grant: 0,
                wake_flags: ASK,
            };
        }
        let mut inline_pointers = [ptr::null_mut(); INLINE_WAITS];
        let mut heap_pointers = Vec::new();
        let pointers = if waits.len() <= INLINE_WAITS {
            &mut inline_pointers[..waits.len()]
        } else {
            heap_pointers.resize(waits.len(), ptr::null_mut());
            heap_pointers.as_mut_slice()
        };
        let first = entries.as_mut_ptr();
        for (index, pointer) in pointers.iter_mut().enumerate() {
            *pointer = first.wrapping_add(index);
        }
        // SAFETY: As in `detach`. Each pointer is to an entry the frontend
        // may write until the call returns.
        unsafe { (self.advance_multi)(pointers.as_ptr(), count) };
        for (wait, entry) in waits.iter_mut().zip(entries.iter()) {
            wait.grant = LinkGrant::from_raw(entry.grant, entry.wake_flags);
        }
    }
}

impl Environment<'_> {
    /// Joins the frontend's link bus (`RETRO_ENVIRONMENT_GET_LINK_INTERFACE`).
    ///
    /// Ask in `init` or `load_game` with the core's port list, and again
    /// when it changes: a new list governs later attaches only, and the
    /// frontend copies it. With no list the frontend learns each port as it
    /// attaches, on no shared medium. `None` when the frontend hosts no bus
    /// for this instance, such as the hidden one it runs for run-ahead:
    /// nothing is plugged in.
    pub fn link_interface(&mut self, ports: Option<&[LinkPortInfo]>) -> Option<LinkInterface> {
        let entries: Vec<_> = ports
            .unwrap_or_default()
            .iter()
            .map(LinkPortInfo::as_raw)
            .collect();
        let mut list: Vec<_> = entries.iter().map(ptr::from_ref).collect();
        list.push(ptr::null());
        let mut interface = raw::retro_link_interface {
            interface_version: raw::RETRO_LINK_INTERFACE_VERSION,
            ports: if ports.is_some() {
                list.as_ptr()
            } else {
                ptr::null()
            },
            ..Default::default()
        };
        let provided = self.call_env(
            raw::RETRO_ENVIRONMENT_GET_LINK_INTERFACE,
            (&mut interface as *mut raw::retro_link_interface).cast::<c_void>(),
        );
        if !provided || interface.interface_version == 0 {
            return None;
        }
        Some(LinkInterface {
            version: interface.interface_version,
            attach: interface.attach?,
            detach: interface.detach?,
            peers: interface.peers?,
            send: interface.send_msg?,
            recv: interface.recv_msg?,
            advance: interface.advance?,
            advance_multi: interface.advance_multi?,
            peek: interface.peek?,
            generation: generation(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{LinkGrant, LinkPortFlag, LinkPortInfo, LinkProtocol, LinkTarget, LinkWake};
    use crate::raw;
    use std::ffi::CStr;
    use std::num::{NonZeroU8, NonZeroU64};

    #[test]
    fn targets_never_turn_a_peer_into_a_broadcast() {
        assert_eq!(LinkTarget::Peer(3).as_raw(), 3);
        assert_eq!(LinkTarget::Broadcast.as_raw(), raw::RETRO_LINK_BROADCAST);
        assert_ne!(
            LinkTarget::Peer(u8::MAX).as_raw(),
            raw::RETRO_LINK_BROADCAST
        );
    }

    #[test]
    fn grants_map_unbounded_to_none_and_drop_unknown_reports() {
        let grant = LinkGrant::from_raw(raw::RETRO_LINK_UNBOUNDED, raw::RETRO_LINK_WAKE_DETACHED);
        assert_eq!(grant, LinkGrant::detached());
        let grant = LinkGrant::from_raw(40, raw::RETRO_LINK_WAKE_MESSAGE | 1 << 31);
        assert_eq!(grant.until, Some(40));
        assert_eq!(grant.wakes, LinkWake::Message);
    }

    #[test]
    fn port_info_gives_zero_for_defaults() {
        let rate = NonZeroU64::new(16_777_216).unwrap();
        let info = LinkPortInfo::new(1, LinkProtocol::GBA_SIO, rate).as_raw();
        assert_eq!(unsafe { CStr::from_ptr(info.protocol_id) }, c"gba-sio");
        assert!(info.desc.is_null());
        assert_eq!(
            (
                info.port,
                info.clock_rate,
                info.max_ports,
                info.flags,
                info.idle_ticks
            ),
            (1, 16_777_216, 0, 0, 0)
        );

        let info = LinkPortInfo {
            description: Some(c"Wireless adapter"),
            max_ports: NonZeroU8::new(5),
            flags: LinkPortFlag::SharedMedium.into(),
            idle_ticks: NonZeroU64::new(1_000),
            ..LinkPortInfo::new(2, LinkProtocol::new(c"gba-wireless"), rate)
        }
        .as_raw();
        assert_eq!(unsafe { CStr::from_ptr(info.desc) }, c"Wireless adapter");
        assert_eq!(
            (info.max_ports, info.flags, info.idle_ticks),
            (5, raw::RETRO_LINK_PORT_SHARED_MEDIUM, 1_000)
        );
    }
}
