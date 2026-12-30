//! Shared C boundary; see `include/hw_model_pipeline.h`. No bus-specific records.
#[cfg(test)]
mod tests;
use crate::{Binding, Dispatch, Fault, Model};
use std::{
    cell::RefCell,
    ffi::{CStr, c_char, c_void},
    panic::{AssertUnwindSafe, catch_unwind},
    ptr, slice,
};

/// Borrowed C input descriptor passed by value.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct Input {
    /// Readable bytes for this call, nullable for zero length.
    pub data: *const u8,
    /// Number of input bytes.
    pub len: usize,
}
/// Caller-owned C output descriptor.
#[derive(Debug)]
#[repr(C)]
pub struct Output {
    /// Writable buffer owned by the caller.
    pub data: *mut u8,
    /// Available space in bytes.
    pub capacity: usize,
    /// Number of published bytes, changed only on success.
    pub written: usize,
}
const OK: u32 = 0;
const REJECT: u32 = 1;
const FATAL: u32 = 2;
type Handle<B> = RefCell<Option<Dispatch<B>>>;

impl Input {
    // The caller owns readable bytes for the duration of this invocation.
    const unsafe fn bytes(&self) -> Option<&[u8]> {
        if self.len == 0 {
            return Some(&[]);
        }
        if self.data.is_null() || self.len > isize::MAX as usize {
            return None;
        }
        Some(unsafe { slice::from_raw_parts(self.data, self.len) })
    }
}
impl Output {
    const fn fits(&self, n: usize) -> bool {
        self.capacity >= n && (n == 0 || !self.data.is_null())
    }
    // No borrowed slice over uninitialized C output storage. Publication is
    // the last operation, after encoding and bounds checks, even on panic.
    const unsafe fn publish(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), self.data, bytes.len()) };
        }
        self.written = bytes.len();
    }
}
fn valid<T>(p: *const T) -> bool {
    !p.is_null() && p.is_aligned()
}

/// # Safety
/// See the C header: valid C string, readable input and exclusive, disjoint
/// output records/buffers. Initialize all fields of the resources descriptor,
/// including `written`. No output or handle is published on failure.
pub unsafe fn open<B: Binding>(
    id: *const c_char,
    config: Input,
    resources: *mut Output,
    handle: *mut *mut c_void,
    factory: impl FnOnce(&[u8]) -> Option<Model<B>>,
) -> u32 {
    if id.is_null() || !valid(resources) || !valid(handle) {
        return REJECT;
    }
    if unsafe { CStr::from_ptr(id) }.to_bytes() != B::ID.as_bytes() {
        return REJECT;
    }
    let destination = unsafe { &mut *resources };
    if !destination.fits(B::MAX_RESOURCES) {
        return REJECT;
    }
    let Some(config) = (unsafe { config.bytes() }) else {
        return REJECT;
    };
    catch_unwind(AssertUnwindSafe(|| {
        let Some(Model {
            resources,
            dispatch,
        }) = factory(config)
        else {
            return REJECT;
        };
        let bytes = resources.as_ref();
        if bytes.len() > B::MAX_RESOURCES {
            return FATAL;
        }
        let slot: Box<Handle<B>> = Box::new(RefCell::new(Some(dispatch)));
        unsafe {
            destination.publish(bytes);
            handle.write(Box::into_raw(slot).cast());
        }
        OK
    }))
    .unwrap_or(FATAL)
}

/// # Safety
/// Use a live handle from this plugin on its owning thread. Buffers (including
/// the initialized output header) must be valid and disjoint for the call.
pub unsafe fn call<B: Binding>(handle: *mut c_void, event: Input, reply: *mut Output) -> u32 {
    if !valid(handle.cast::<Handle<B>>()) {
        return REJECT;
    }
    let slot = unsafe { &*handle.cast::<Handle<B>>() };
    let Ok(mut owner) = slot.try_borrow_mut() else {
        return REJECT;
    };
    let Some(dispatch) = owner.as_mut() else {
        return FATAL;
    };
    if !valid(reply) {
        return REJECT;
    }
    let destination = unsafe { &mut *reply };
    if !destination.fits(B::MAX_REPLY) {
        return REJECT;
    }
    let Some(input) = (unsafe { event.bytes() }) else {
        return REJECT;
    };
    match catch_unwind(AssertUnwindSafe(|| {
        let event = B::decode(input).ok_or(Fault::Rejected)?;
        let encoded = B::encode(dispatch(event)?).ok_or(Fault::Fatal)?;
        let bytes = encoded.as_ref();
        if bytes.len() > B::MAX_REPLY {
            return Err(Fault::Fatal);
        }
        unsafe { destination.publish(bytes) };
        Ok(())
    })) {
        Ok(Ok(())) => OK,
        Ok(Err(Fault::Rejected)) => REJECT,
        _ => {
            let old = owner.take();
            let _ = catch_unwind(AssertUnwindSafe(|| drop(old)));
            FATAL
        }
    }
}

/// # Safety
/// Pass null or a live, exclusive handle from this plugin exactly once, on
/// its owning thread and outside any call.
pub unsafe fn close<B: Binding>(handle: *mut c_void) {
    if !handle.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            drop(unsafe { Box::from_raw(handle.cast::<Handle<B>>()) });
        }));
    }
}

/// Define the three C symbols in the consumer cdylib. No Rust type crosses
/// the ABI. All unsafe conversions and lifecycle rules live above.
#[macro_export]
macro_rules! export_model {
    ($binding:ty, $factory:path) => {
        /// # Safety
        /// The shared hw_model_pipeline.h open contract applies.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn hmp_plugin_open(
            id: *const ::std::ffi::c_char,
            config: $crate::ffi::Input,
            resources: *mut $crate::ffi::Output,
            handle: *mut *mut ::std::ffi::c_void,
        ) -> u32 {
            unsafe { $crate::ffi::open::<$binding>(id, config, resources, handle, $factory) }
        }
        /// # Safety
        /// The shared hw_model_pipeline.h call contract applies.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn hmp_plugin_call(
            handle: *mut ::std::ffi::c_void,
            input: $crate::ffi::Input,
            output: *mut $crate::ffi::Output,
        ) -> u32 {
            unsafe { $crate::ffi::call::<$binding>(handle, input, output) }
        }
        /// # Safety
        /// The shared hw_model_pipeline.h close contract applies.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn hmp_plugin_close(handle: *mut ::std::ffi::c_void) {
            unsafe { $crate::ffi::close::<$binding>(handle) }
        }
    };
}
