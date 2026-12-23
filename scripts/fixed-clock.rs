// Holds the demo server's date still while the usage guide's pictures are
// taken. scripts/guide-shots.sh compiles this file and loads it into the demo
// server only (LD_PRELOAD, so Linux only). The server itself has no setting
// for its date: nothing here is part of its build.
//
// FIXED_CLOCK is the date, in seconds since 1970. Timers and time limits use
// the monotonic clock and keep running.

use std::ffi::{CStr, c_char, c_int, c_long, c_void};
use std::sync::OnceLock;

#[repr(C)]
pub struct Timespec {
    sec: c_long,
    nsec: c_long,
}

type ClockGettime = unsafe extern "C" fn(c_int, *mut Timespec) -> c_int;

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

const CLOCK_REALTIME: c_int = 0;
const CLOCK_REALTIME_COARSE: c_int = 5;
/// dlsym's "the next library after this one": the C library's own function.
const RTLD_NEXT: *mut c_void = -1isize as *mut c_void;
const NAME: &CStr = c"clock_gettime";

/// Rust's `SystemTime::now`, which `chrono::Utc::now` calls, ends up here.
///
/// # Safety
/// As for the C library's `clock_gettime`: `out` points to a timespec.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn clock_gettime(clock: c_int, out: *mut Timespec) -> c_int {
    static FIXED: OnceLock<c_long> = OnceLock::new();
    static REAL: OnceLock<ClockGettime> = OnceLock::new();
    if matches!(clock, CLOCK_REALTIME | CLOCK_REALTIME_COARSE) {
        let sec = *FIXED.get_or_init(|| {
            let v = std::env::var("FIXED_CLOCK")
                .ok()
                .and_then(|v| v.parse().ok());
            v.expect("FIXED_CLOCK must be a date in seconds since 1970")
        });
        // SAFETY: the caller promises `out` is a valid timespec.
        unsafe { out.write(Timespec { sec, nsec: 0 }) };
        return 0;
    }
    let real = REAL.get_or_init(|| {
        // SAFETY: a valid name, and the C library's function has this type.
        unsafe {
            let f = dlsym(RTLD_NEXT, NAME.as_ptr());
            assert!(!f.is_null(), "no clock_gettime in the C library");
            std::mem::transmute::<*mut c_void, ClockGettime>(f)
        }
    });
    // SAFETY: the same call, passed on unchanged.
    unsafe { real(clock, out) }
}
