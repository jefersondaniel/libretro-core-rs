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
    CoreDisconnected(u16),
}

/// A callback the scripted frontend makes into the core.
#[derive(Clone, Copy, Debug)]
enum FrontendCall {
    Stop,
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
                FrontendCall::Stop => netpacket_stop_trampoline(),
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
}

impl Default for ScriptedCore {
    fn default() -> Self {
        Self {
            session: None,
            run: |_| {},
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
    }

    fn netpacket_stop(&mut self) {
        trace(Trace::CoreStopped);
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
    frontend().calls_during_sends = VecDeque::from([vec![FrontendCall::Stop]]);

    retro_run_or_abort_on_deadlock();

    let trace = take_trace();
    assert!(
        !trace.contains(&Trace::FrontendSent(b"second".to_vec())),
        "{trace:?}"
    );
    assert!(!last_session().is_active());

    clear_global_test_core();
}
