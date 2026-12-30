use super::*;
use crate::{Fault, Session};
use hw_model_pipeline::{Stage, StagePorts, StepOutcome};
use std::{cell::Cell, num::NonZeroUsize, rc::Rc};

struct Test;
impl Binding for Test {
    const ID: &'static str = "ffi-control";
    const MAX_RESOURCES: usize = 0;
    const MAX_REPLY: usize = 1;
    type Resources = [u8; 0];
    type Event = u8;
    type Reply = u8;
    type EncodedReply = Vec<u8>;
    fn decode(bytes: &[u8]) -> Option<u8> {
        let &[n] = bytes else { return None };
        Some(n)
    }
    fn encode(n: u8) -> Option<Vec<u8>> {
        match n {
            9 => None,
            10 => Some(vec![0, 0]),
            _ => Some(vec![n]),
        }
    }
}

struct Device {
    handle: Rc<Cell<*mut c_void>>,
    accepts: Rc<Cell<usize>>,
}

impl StagePorts for Device {
    type Input = u8;
    type Output = u8;
    type Error = Fault;
}

impl Stage<()> for Device {
    fn step(&mut self, (): &mut (), input: &mut Option<u8>) -> StepOutcome<u8, Fault> {
        let Some(n) = input.take() else {
            return StepOutcome::InProgress;
        };
        self.accepts.set(self.accepts.get() + 1);
        if n == 7 {
            let mut nested = 0xee;
            let (rc, written) = dispatch(self.handle.get(), 8, &mut nested, 1);
            assert_eq!((rc, written, nested), (REJECT, 99, 0xee));
        }
        assert_ne!(n, 11, "panic after commit");
        StepOutcome::Complete(Ok(n))
    }
}

fn dispatch(h: *mut c_void, n: u8, byte: &mut u8, capacity: usize) -> (u32, usize) {
    let mut out = Output {
        data: byte,
        capacity,
        written: 99,
    };
    let rc = unsafe {
        call::<Test>(
            h,
            Input {
                data: &raw const n,
                len: 1,
            },
            &raw mut out,
        )
    };
    (rc, out.written)
}

#[test]
fn mismatched_binding_does_not_invoke_factory_and_preflight_precedes_dispatch() {
    for terminal in [9, 10, 11] {
        let count = Rc::new(Cell::new(0));
        let backlink = Rc::new(Cell::new(ptr::null_mut()));
        let device = Device {
            handle: backlink.clone(),
            accepts: count.clone(),
        };
        let mut h = ptr::null_mut();
        let empty = || Input {
            data: ptr::null(),
            len: 0,
        };
        let mut resources = Output {
            data: ptr::null_mut(),
            capacity: 0,
            written: 88,
        };
        unsafe {
            let rc = open::<Test>(
                c"other".as_ptr(),
                empty(),
                &raw mut resources,
                &raw mut h,
                |_| panic!("must not run"),
            );
            assert_eq!((rc, resources.written, h), (REJECT, 88, ptr::null_mut()));
            let rc = open::<Test>(
                c"ffi-control".as_ptr(),
                empty(),
                &raw mut resources,
                &raw mut h,
                |_| Some(Model::new([], Session::new(device, NonZeroUsize::MIN))),
            );
            assert_eq!((rc, resources.written), (OK, 0));
        }
        backlink.set(h);
        let mut byte = 0xee;
        assert_eq!(dispatch(h, 7, &mut byte, 0), (REJECT, 99));
        assert_eq!((count.get(), byte), (0, 0xee));
        assert_eq!(dispatch(h, 7, &mut byte, 1), (OK, 1)); // nested call rejected
        assert_eq!((count.get(), byte), (1, 7));
        assert_eq!(dispatch(h, terminal, &mut byte, 1), (FATAL, 99));
        assert_eq!(dispatch(h, 1, &mut byte, 1), (FATAL, 99));
        assert_eq!((count.get(), byte), (2, 7));
        unsafe { close::<Test>(h) };
    }
}

#[test]
fn a_factory_failure_publishes_neither_resources_nor_a_handle() {
    let mut resources = Output {
        data: ptr::null_mut(),
        capacity: 0,
        written: 19,
    };
    let config = Input {
        data: ptr::null(),
        len: 0,
    };
    for (fail, expected) in [(false, REJECT), (true, FATAL)] {
        let mut handle = ptr::null_mut();
        let result = unsafe {
            open::<Test>(
                c"ffi-control".as_ptr(),
                config,
                &raw mut resources,
                &raw mut handle,
                |_| {
                    assert!(!fail, "factory failed");
                    None
                },
            )
        };
        assert_eq!(
            (result, resources.written, handle),
            (expected, 19, ptr::null_mut())
        );
    }
}

#[test]
fn close_releases_live_models_and_fatal_calls_release_before_close() {
    for fail in [false, true] {
        let owner = Rc::new(Cell::new(0));
        let retained = Rc::downgrade(&owner);
        let device = Device {
            handle: Rc::default(),
            accepts: owner,
        };
        let mut handle = ptr::null_mut();
        let mut resources = Output {
            data: ptr::null_mut(),
            capacity: 0,
            written: 8,
        };
        let result = unsafe {
            open::<Test>(
                c"ffi-control".as_ptr(),
                Input {
                    data: ptr::null(),
                    len: 0,
                },
                &raw mut resources,
                &raw mut handle,
                |_| Some(Model::new([], Session::new(device, NonZeroUsize::MIN))),
            )
        };
        assert_eq!((result, resources.written), (OK, 0));
        assert!(retained.upgrade().is_some());
        if fail {
            let mut byte = 0;
            assert_eq!(dispatch(handle, 9, &mut byte, 1), (FATAL, 99));
            assert!(retained.upgrade().is_none());
            assert_eq!(dispatch(handle, 1, &mut byte, 1), (FATAL, 99));
        }
        unsafe { close::<Test>(handle) };
        assert!(retained.upgrade().is_none());
    }
}
