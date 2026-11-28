//! Netpacket callbacks that a frontend makes from inside the frontend
//! functions a core calls, checked against a scripted frontend.
//!
//! The scripted frontend behaves like RetroArch: `poll_receive` delivers the
//! packets it reads (and a disconnect or stop) before it returns, and `send`
//! may report a failed connection with a disconnect before it returns.

use crate::tests::{
    clear_global_test_core, install_global_test_core, retro_run_or_abort_on_deadlock,
    serial_test_guard,
};
use crate::*;
use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};

/// What the scripted frontend and the core saw, in the order it happened.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Trace {
    RunBegan,
    RunEnded,
    FrontendSent(Vec<u8>),
    FrontendPolled,
    CoreReceived(u16, Vec<u8>),
    CoreStopped,
    CoreConnected(u16),
    CoreDisconnected(u16),
    PollReturned(bool),
    /// What the frontend got back from `connected`.
    ConnectedAnswer(u16, bool),
}

/// A callback the scripted frontend makes into the core.
#[derive(Clone, Copy, Debug)]
enum FrontendCall {
    Receive(u16, &'static [u8]),
    Stop,
    Connected(u16),
    Disconnected(u16),
}

struct ScriptedFrontend {
    trace: Vec<Trace>,
    /// Each send takes the next entry and makes its calls before returning.
    calls_during_sends: VecDeque<Vec<FrontendCall>>,
    /// Each poll takes the next entry and makes its calls before returning.
    calls_during_polls: VecDeque<Vec<FrontendCall>>,
    /// The sessions the core was given, oldest first.
    sessions: Vec<NetpacketSession>,
}

impl ScriptedFrontend {
    const fn new() -> Self {
        Self {
            trace: Vec::new(),
            calls_during_sends: VecDeque::new(),
            calls_during_polls: VecDeque::new(),
            sessions: Vec::new(),
        }
    }
}

static SCRIPTED_FRONTEND: Mutex<ScriptedFrontend> = Mutex::new(ScriptedFrontend::new());

fn frontend() -> MutexGuard<'static, ScriptedFrontend> {
    SCRIPTED_FRONTEND
        .lock()
        .expect("scripted frontend mutex poisoned")
}

fn trace(event: Trace) {
    frontend().trace.push(event);
}

fn take_trace() -> Vec<Trace> {
    std::mem::take(&mut frontend().trace)
}

/// Makes `calls`, with the frontend mutex released so the core can send.
fn make_calls(calls: Vec<FrontendCall>) {
    for call in calls {
        // SAFETY: the trampolines are the functions the wrapper hands the
        // frontend; these calls follow the libretro netpacket ABI.
        unsafe {
            match call {
                FrontendCall::Receive(client_id, data) => {
                    netpacket_receive_trampoline(data.as_ptr().cast(), data.len(), client_id)
                }
                FrontendCall::Stop => netpacket_stop_trampoline(),
                FrontendCall::Connected(client_id) => {
                    let accepted = netpacket_connected_trampoline(client_id);
                    trace(Trace::ConnectedAnswer(client_id, accepted));
                }
                FrontendCall::Disconnected(client_id) => {
                    netpacket_disconnected_trampoline(client_id)
                }
            }
        }
    }
}

unsafe extern "C" fn scripted_send(
    _flags: i32,
    buf: *const std::ffi::c_void,
    len: usize,
    _client_id: u16,
) {
    let data = if buf.is_null() || len == 0 {
        Vec::new()
    } else {
        // SAFETY: the wrapper passes a slice it owns for the call.
        unsafe { std::slice::from_raw_parts(buf.cast::<u8>(), len) }.to_vec()
    };
    let calls = {
        let mut frontend = frontend();
        frontend.trace.push(Trace::FrontendSent(data));
        frontend.calls_during_sends.pop_front().unwrap_or_default()
    };
    make_calls(calls);
}

unsafe extern "C" fn scripted_poll_receive() {
    let calls = {
        let mut frontend = frontend();
        frontend.trace.push(Trace::FrontendPolled);
        frontend.calls_during_polls.pop_front().unwrap_or_default()
    };
    make_calls(calls);
}

/// A core whose behaviour each test sets through plain function hooks, and
/// which traces every callback it gets.
struct ScriptedCore {
    session: Option<NetpacketSession>,
    run: fn(&mut ScriptedCore),
    /// Runs after a received packet is traced.
    receive: fn(&mut ScriptedCore, Netpacket<'_>),
    /// The answer to `connected`, after it is traced.
    connected: fn(NetplayClientId) -> bool,
}

impl Default for ScriptedCore {
    fn default() -> Self {
        Self {
            session: None,
            run: |_| {},
            receive: |_, _| {},
            connected: |_| true,
        }
    }
}

impl ScriptedCore {
    fn session(&self) -> NetpacketSession {
        self.session.expect("the frontend started a session")
    }

    fn send(&self, data: &[u8]) {
        self.session()
            .send(NetpacketTarget::Broadcast, NetpacketFlags::reliable(), data);
    }

    fn poll(&mut self) -> bool {
        let polled = self.session().poll_receive(self);
        trace(Trace::PollReturned(polled));
        polled
    }
}

impl Core for ScriptedCore {
    fn system_info(&self) -> SystemInfo {
        SystemInfo::new("netpacket-reentrancy-core", "0.0.0")
    }

    fn av_info(&self) -> SystemAvInfo {
        SystemAvInfo::default()
    }

    fn run(&mut self, _runtime: &mut Runtime<'_>) {
        trace(Trace::RunBegan);
        (self.run)(self);
        trace(Trace::RunEnded);
    }

    fn netpacket_start(&mut self, session: NetpacketSession) {
        frontend().sessions.push(session);
        self.session = Some(session);
    }

    fn netpacket_receive(&mut self, packet: Netpacket<'_>) {
        trace(Trace::CoreReceived(
            packet.client_id.as_raw(),
            packet.data.to_vec(),
        ));
        (self.receive)(self, packet);
    }

    fn netpacket_stop(&mut self) {
        trace(Trace::CoreStopped);
    }

    fn netpacket_connected(&mut self, client_id: NetplayClientId) -> bool {
        trace(Trace::CoreConnected(client_id.as_raw()));
        (self.connected)(client_id)
    }

    fn netpacket_disconnected(&mut self, client_id: NetplayClientId) {
        trace(Trace::CoreDisconnected(client_id.as_raw()));
    }
}

/// Installs a scripted core and starts a host session for it.
fn install(configure: impl FnOnce(&mut ScriptedCore)) {
    *frontend() = ScriptedFrontend::new();
    let mut core = ScriptedCore::default();
    configure(&mut core);
    install_global_test_core(core);
    start_session();
}

fn start_session() {
    // SAFETY: called from outside any callback, as the frontend does.
    unsafe { netpacket_start_trampoline(0, Some(scripted_send), Some(scripted_poll_receive)) };
}

fn script_sends(calls: impl IntoIterator<Item = Vec<FrontendCall>>) {
    frontend().calls_during_sends = calls.into_iter().collect();
}

fn script_polls(calls: impl IntoIterator<Item = Vec<FrontendCall>>) {
    frontend().calls_during_polls = calls.into_iter().collect();
}

fn last_session() -> NetpacketSession {
    *frontend()
        .sessions
        .last()
        .expect("the frontend started a session")
}

#[test]
fn a_stopped_session_no_longer_reaches_the_frontend() {
    let _guard = serial_test_guard();
    install(|core| core.run = |core| core.send(b"frame"));

    retro_run_or_abort_on_deadlock();
    let first = last_session();
    assert!(first.is_active());
    // SAFETY: called from outside any callback, as the frontend does.
    unsafe { netpacket_stop_trampoline() };
    assert!(!first.is_active());
    retro_run_or_abort_on_deadlock();
    assert_eq!(
        take_trace(),
        vec![
            Trace::RunBegan,
            Trace::FrontendSent(b"frame".to_vec()),
            Trace::RunEnded,
            Trace::CoreStopped,
            Trace::RunBegan,
            Trace::RunEnded,
        ]
    );

    // A new session reaches the frontend; the stale copy of the old one
    // stays inactive.
    start_session();
    assert!(!first.is_active());
    assert!(last_session().is_active());
    retro_run_or_abort_on_deadlock();
    assert_eq!(
        take_trace(),
        vec![
            Trace::RunBegan,
            Trace::FrontendSent(b"frame".to_vec()),
            Trace::RunEnded,
        ]
    );

    // A session the frontend never stopped ends with the core.
    __private::retro_deinit();
    assert!(!last_session().is_active());

    clear_global_test_core();
}

#[test]
fn a_stop_during_a_send_invalidates_the_session_at_once() {
    let _guard = serial_test_guard();
    install(|core| {
        core.run = |core| {
            core.send(b"first");
            core.send(b"second");
        }
    });
    script_sends([vec![FrontendCall::Stop]]);

    retro_run_or_abort_on_deadlock();

    let trace = take_trace();
    assert!(
        !trace.contains(&Trace::FrontendSent(b"second".to_vec())),
        "{trace:?}"
    );
    assert!(!last_session().is_active());

    clear_global_test_core();
}

#[test]
fn packets_and_a_disconnect_read_during_a_poll_reach_the_core_before_it_returns() {
    let _guard = serial_test_guard();
    install(|core| {
        core.run = |core| {
            core.poll();
        }
    });
    script_polls([vec![
        FrontendCall::Receive(1, b"first"),
        FrontendCall::Receive(1, b"second"),
        FrontendCall::Disconnected(1),
    ]]);

    retro_run_or_abort_on_deadlock();

    assert_eq!(
        take_trace(),
        vec![
            Trace::RunBegan,
            Trace::FrontendPolled,
            Trace::CoreReceived(1, b"first".to_vec()),
            Trace::CoreReceived(1, b"second".to_vec()),
            Trace::CoreDisconnected(1),
            Trace::PollReturned(true),
            Trace::RunEnded,
        ]
    );

    clear_global_test_core();
}

#[test]
fn a_stop_during_a_poll_ends_the_session_for_later_sends_and_polls() {
    let _guard = serial_test_guard();
    install(|core| {
        core.run = |core| {
            core.poll();
            core.send(b"late");
            core.session().flush(NetpacketTarget::Broadcast);
            core.poll();
        }
    });
    script_polls([vec![FrontendCall::Receive(1, b"last"), FrontendCall::Stop]]);

    retro_run_or_abort_on_deadlock();

    assert_eq!(
        take_trace(),
        vec![
            Trace::RunBegan,
            Trace::FrontendPolled,
            Trace::CoreReceived(1, b"last".to_vec()),
            Trace::CoreStopped,
            Trace::PollReturned(true),
            Trace::PollReturned(false),
            Trace::RunEnded,
        ]
    );
    assert!(!last_session().is_active());

    clear_global_test_core();
}

#[test]
fn a_poll_from_inside_netpacket_receive_is_refused() {
    let _guard = serial_test_guard();
    install(|core| {
        core.run = |core| {
            core.poll();
        };
        core.receive = |core, _| {
            core.poll();
        };
    });
    // The second poll's calls would show if a refused poll reached the
    // frontend.
    script_polls([
        vec![FrontendCall::Receive(1, b"polled")],
        vec![FrontendCall::Receive(1, b"never")],
    ]);

    // A receive between frames, outside any poll.
    let between_frames = b"between frames";
    // SAFETY: called from outside any callback, as the frontend does.
    unsafe {
        netpacket_receive_trampoline(between_frames.as_ptr().cast(), between_frames.len(), 2)
    };
    // A receive delivered during a poll.
    retro_run_or_abort_on_deadlock();

    assert_eq!(
        take_trace(),
        vec![
            Trace::CoreReceived(2, b"between frames".to_vec()),
            Trace::PollReturned(false),
            Trace::RunBegan,
            Trace::FrontendPolled,
            Trace::CoreReceived(1, b"polled".to_vec()),
            Trace::PollReturned(false),
            Trace::PollReturned(true),
            Trace::RunEnded,
        ]
    );

    clear_global_test_core();
}

#[test]
fn a_poll_from_a_thread_without_a_core_callback_is_refused() {
    let _guard = serial_test_guard();
    install(|_| {});
    script_polls([vec![FrontendCall::Receive(1, b"never")]]);

    let session = last_session();
    let polled = std::thread::spawn(move || session.poll_receive(&mut ScriptedCore::default()))
        .join()
        .expect("the polling thread should not panic");

    assert!(!polled);
    assert_eq!(take_trace(), Vec::new());

    clear_global_test_core();
}

#[test]
fn a_panic_in_a_receive_during_a_poll_is_contained() {
    let _guard = serial_test_guard();
    install(|core| {
        core.run = |core| {
            core.poll();
        };
        core.receive = |_, packet| {
            if packet.data == b"panic" {
                panic!("intentional netpacket_receive panic");
            }
        };
    });
    script_polls([vec![
        FrontendCall::Receive(1, b"panic"),
        FrontendCall::Receive(1, b"after"),
    ]]);

    retro_run_or_abort_on_deadlock();

    // The packet after the panic still reaches the core: the poll target was
    // put back when the panic was contained.
    assert_eq!(
        take_trace(),
        vec![
            Trace::RunBegan,
            Trace::FrontendPolled,
            Trace::CoreReceived(1, b"panic".to_vec()),
            Trace::CoreReceived(1, b"after".to_vec()),
            Trace::PollReturned(true),
            Trace::RunEnded,
        ]
    );

    clear_global_test_core();
}

#[test]
fn connected_during_a_poll_gets_the_core_answer_and_outside_a_poll_is_rejected() {
    let _guard = serial_test_guard();
    install(|core| {
        core.run = |core| {
            core.poll();
            core.send(b"after the poll");
        };
        core.connected = |client_id| client_id.as_raw() == 5;
    });
    script_polls([vec![FrontendCall::Connected(5), FrontendCall::Connected(6)]]);
    script_sends([vec![FrontendCall::Connected(5)]]);

    retro_run_or_abort_on_deadlock();

    assert_eq!(
        take_trace(),
        vec![
            Trace::RunBegan,
            Trace::FrontendPolled,
            Trace::CoreConnected(5),
            Trace::ConnectedAnswer(5, true),
            Trace::CoreConnected(6),
            Trace::ConnectedAnswer(6, false),
            Trace::PollReturned(true),
            Trace::FrontendSent(b"after the poll".to_vec()),
            // Nested outside a poll the core cannot be reached: fail closed.
            Trace::ConnectedAnswer(5, false),
            Trace::RunEnded,
        ]
    );

    clear_global_test_core();
}
