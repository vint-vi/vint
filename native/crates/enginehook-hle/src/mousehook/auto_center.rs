use super::*;

/// When the title may turn the vehicle camera back behind the vehicle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AutoCenter {
    /// Once the mouse has rested: a controller's camera is the title's own.
    WhenMouseRests,
    Never,
    Always,
}

/// How long the mouse has to rest first.
const MOUSE_RESTS_US: u64 = 1_500_000;

impl AutoCenter {
    const ALL: [AutoCenter; 3] = [AutoCenter::WhenMouseRests, AutoCenter::Never, AutoCenter::Always];

    /// By the value of `ENGINEHOOK_VEHICLE_AUTO_CENTER`.
    pub(super) fn named(value: Option<&str>) -> AutoCenter {
        AutoCenter::ALL.into_iter().find(|a| Some(a.name()) == value).unwrap_or(AutoCenter::WhenMouseRests)
    }

    pub fn name(self) -> &'static str {
        match self {
            AutoCenter::WhenMouseRests => "auto",
            AutoCenter::Never => "0",
            AutoCenter::Always => "1",
        }
    }

    /// Whether the camera stays where it is at `now`.
    pub(super) fn holds(self, mouse_moved_us: u64, now_us: u64) -> bool {
        match self {
            AutoCenter::WhenMouseRests => mouse_moved_us != 0 && now_us.saturating_sub(mouse_moved_us) < MOUSE_RESTS_US,
            AutoCenter::Never => true,
            AutoCenter::Always => false,
        }
    }
}

pub fn vehicle_auto_center() -> AutoCenter {
    AutoCenter::ALL[usize::from(AUTO_CENTER.load(Ordering::Relaxed)) % AutoCenter::ALL.len()]
}

/// F7: the next of the three.
pub fn next_vehicle_auto_center() -> AutoCenter {
    AUTO_CENTER.store((vehicle_auto_center() as u8 + 1) % AutoCenter::ALL.len() as u8, Ordering::Relaxed);
    let now = vehicle_auto_center();
    tracing::info!(auto_center = ?now, "vehicle camera auto-center changed (F7)");
    now
}

pub(super) unsafe fn reset_spring(spring: *mut u8, val: f32) {
    unsafe {
        spring.cast::<f32>().write_unaligned(val);
        spring.add(0x04).cast::<f32>().write_unaligned(0.0);
        spring.add(0x10).cast::<f32>().write_unaligned(val);
        spring.add(0x18).cast::<f32>().write_unaligned(1.0);
    }
}

pub(super) unsafe fn apply_auto_center_hold(ac: u64, cur_h: f32, cur_p: f32) {
    if !ptr_ok(ac) {
        return;
    }
    let out = [cur_h, cur_p, 0.0f32, 0.0f32];
    unsafe {
        let out_ptr = ((ac + 0xe8) as *const u64).read_unaligned();
        if ptr_ok(out_ptr) {
            (out_ptr as *mut [f32; 4]).write_unaligned(out);
        }
        let ac_ptr = ac as *mut u8;
        ac_ptr.add(0xf0).cast::<[f32; 4]>().write_unaligned(out);
        reset_spring(ac_ptr.add(0x48), 0.0);
        reset_spring(ac_ptr.add(0x64), 0.0);
        reset_spring(ac_ptr.add(0x80), cur_h);
        reset_spring(ac_ptr.add(0x9c), cur_p);
        ac_ptr.add(0x178).cast::<f32>().write_unaligned(0.0);
    }
}

pub(super) unsafe extern "C" fn auto_center_before(regs: *mut Regs) {
    let regs = unsafe { &mut *regs };
    if !vehicle_auto_center().holds(gameinput::mouse_moved_us(), gameinput::monotonic_us())
        || (regs.rdx & 0xff) != 0
        || vehicle_seat() == VehicleSeat::None
    {
        return;
    }
    let ac = regs.rcx;
    if !ptr_ok(ac) {
        return;
    }
    let after = AUTO_CENTER_AFTER.load(Ordering::Relaxed);
    if after == 0 {
        return;
    }
    let (cur_h, cur_p) = unsafe {
        let h_ptr = ((ac + 0xd8) as *const u64).read_unaligned();
        let p_ptr = ((ac + 0xe0) as *const u64).read_unaligned();
        if !ptr_ok(h_ptr) || !ptr_ok(p_ptr) {
            return;
        }
        (
            (h_ptr as *const f32).read_unaligned(),
            (p_ptr as *const f32).read_unaligned(),
        )
    };
    if !cur_h.is_finite() || !cur_p.is_finite() {
        return;
    }
    AUTO_CENTER_CALLS.with(|c| c.borrow_mut().push((regs.ret, ac, cur_h, cur_p)));
    regs.ret = after as u64;
}

pub(super) unsafe extern "C" fn auto_center_after(_rax: u64, slot: *mut u64) {
    let Some((ret, ac, cur_h, cur_p)) = AUTO_CENTER_CALLS.with(|c| c.borrow_mut().pop()) else {
        lost_return("auto-center");
    };
    unsafe { *slot = ret };

    let _ = std::panic::catch_unwind(|| {
        unsafe { apply_auto_center_hold(ac, cur_h, cur_p) };
    });
}
