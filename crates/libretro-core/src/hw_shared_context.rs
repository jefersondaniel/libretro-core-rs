//! OpenGL contexts that share objects with the core's, for the core's own
//! threads.
//!
//! Textures, buffers, shaders, programs and syncs made on one context of the
//! share group are seen on the others; framebuffers and vertex arrays are
//! not. A core renders on another thread into a texture of its own, with a
//! fence its own context waits on in `run`, or compiles shaders there.

use std::ffi::c_void;
use std::marker::PhantomData;
use std::ptr::{self, NonNull};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, ThreadId};

use crate::{Environment, raw};

/// Whether the hardware context that shared contexts belong to still lives.
#[derive(Debug)]
pub(crate) struct HwContextLife {
    alive: Mutex<bool>,
}

impl HwContextLife {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            alive: Mutex::new(true),
        })
    }

    fn is_alive(&self) -> bool {
        *self.alive.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `call` while the hardware context lives, holding off its end
    /// until `call` returns.
    fn while_alive<T>(&self, call: impl FnOnce() -> T) -> Option<T> {
        let alive = self.alive.lock().unwrap_or_else(PoisonError::into_inner);
        (*alive).then(call)
    }

    /// Waits for a call in progress, then refuses the later ones.
    pub(crate) fn end(&self) {
        *self.alive.lock().unwrap_or_else(PoisonError::into_inner) = false;
    }
}

type MakeCurrent = unsafe extern "C" fn(*mut raw::retro_hw_shared_context, bool) -> bool;
type Destroy = unsafe extern "C" fn(*mut raw::retro_hw_shared_context);

/// Makes OpenGL contexts in the share group of the core's context, of the
/// same API, version and profile.
#[derive(Clone, Debug)]
pub struct HwSharedContextInterface {
    raw: raw::retro_hw_shared_context_interface,
    life: Arc<HwContextLife>,
    run_thread: ThreadId,
}

impl HwSharedContextInterface {
    /// A new context, current on no thread. Make them up front, one for each
    /// thread: each costs the driver a context. `None` when the frontend
    /// cannot make one, off the thread that calls `run`, or once the
    /// hardware context is gone.
    pub fn create(&self) -> Option<HwSharedContext> {
        if thread::current().id() != self.run_thread {
            return None;
        }
        let (create, make_current, destroy) =
            (self.raw.create?, self.raw.make_current?, self.raw.destroy?);
        // SAFETY: The frontend's entry point, called on the thread that
        // calls `run` while the hardware context lives.
        let handle = self.life.while_alive(|| unsafe { create() })?;
        Some(HwSharedContext {
            handle: NonNull::new(handle)?,
            make_current,
            destroy,
            current: false,
            life: Arc::clone(&self.life),
            run_thread: self.run_thread,
        })
    }
}

/// An OpenGL context made with [`HwSharedContextInterface`], destroyed on
/// drop.
///
/// Move it to a thread of the core's own and make it current there. It has
/// no window framebuffer: draw into framebuffers of its own. Look functions
/// up with `Runtime::hw_proc_address`. Drop it on the thread that calls
/// `run`, in `run` or `hw_context_destroy`. Dropped elsewhere, while
/// current, or after the hardware context is gone, it is left to the
/// frontend.
#[derive(Debug)]
pub struct HwSharedContext {
    handle: NonNull<raw::retro_hw_shared_context>,
    make_current: MakeCurrent,
    destroy: Destroy,
    /// Current on some thread, as a forgotten guard can leave it.
    current: bool,
    life: Arc<HwContextLife>,
    run_thread: ThreadId,
}

// SAFETY: The header makes these contexts for threads of the core's own.
// Each frontend call waits on the hardware context's life, `&mut self` keeps
// the calls on one context from overlapping, and `current` keeps the context
// current on one thread at a time.
unsafe impl Send for HwSharedContext {}

impl HwSharedContext {
    /// Makes the context current on this thread until the guard drops.
    /// `None` when the frontend cannot, while the context is current
    /// elsewhere, or once the hardware context is gone.
    pub fn make_current(&mut self) -> Option<HwSharedContextCurrent<'_>> {
        if self.current {
            return None;
        }
        let (make_current, handle) = (self.make_current, self.handle.as_ptr());
        // SAFETY: A live context that is current on no thread.
        let made = self
            .life
            .while_alive(|| unsafe { make_current(handle, true) })?;
        if !made {
            return None;
        }
        self.current = true;
        Some(HwSharedContextCurrent {
            context: self,
            _not_send: PhantomData,
        })
    }
}

impl Drop for HwSharedContext {
    fn drop(&mut self) {
        if self.current || thread::current().id() != self.run_thread {
            return;
        }
        let (destroy, handle) = (self.destroy, self.handle.as_ptr());
        // SAFETY: A live context, current on no thread, destroyed once on
        // the thread that calls `run`.
        self.life.while_alive(|| unsafe { destroy(handle) });
    }
}

/// Keeps a shared context current on this thread, and makes none current
/// when dropped.
#[derive(Debug)]
pub struct HwSharedContextCurrent<'a> {
    context: &'a mut HwSharedContext,
    _not_send: PhantomData<*mut ()>,
}

impl Drop for HwSharedContextCurrent<'_> {
    fn drop(&mut self) {
        let context = &mut *self.context;
        let (make_current, handle) = (context.make_current, context.handle.as_ptr());
        // SAFETY: The thread the guard made the context current on: the
        // guard is not `Send`.
        context
            .life
            .while_alive(|| unsafe { make_current(handle, false) });
        context.current = false;
    }
}

impl Environment<'_> {
    /// Makes OpenGL contexts for the core's own threads
    /// (`RETRO_ENVIRONMENT_GET_HW_SHARED_CONTEXT_INTERFACE`).
    ///
    /// Ask from `hw_context_reset` on. Destroy every context made before
    /// `hw_context_destroy` returns. `None` when the frontend cannot make
    /// them for its video driver: keep OpenGL work on the thread that calls
    /// `run` then.
    pub fn hw_shared_context_interface(&mut self) -> Option<HwSharedContextInterface> {
        let mut interface = ptr::null::<raw::retro_hw_shared_context_interface>();
        if !self.call_env(
            raw::RETRO_ENVIRONMENT_GET_HW_SHARED_CONTEXT_INTERFACE,
            (&mut interface as *mut *const raw::retro_hw_shared_context_interface).cast::<c_void>(),
        ) || interface.is_null()
        {
            return None;
        }
        // SAFETY: On success the frontend stored its interface. Its functions
        // are copied out and called only while the hardware context lives.
        let raw = unsafe { *interface };
        if raw.interface_version < raw::RETRO_HW_SHARED_CONTEXT_INTERFACE_VERSION {
            return None;
        }
        let life = match &self.state.hw_context_life {
            Some(life) if life.is_alive() => Arc::clone(life),
            _ => {
                let life = HwContextLife::new();
                self.state.hw_context_life = Some(Arc::clone(&life));
                life
            }
        };
        Some(HwSharedContextInterface {
            raw,
            life,
            run_thread: thread::current().id(),
        })
    }
}
