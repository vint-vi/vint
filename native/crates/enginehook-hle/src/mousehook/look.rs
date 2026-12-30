use super::*;

pub(super) unsafe extern "C" fn look_entered(regs: *mut Regs) {
    let regs = unsafe { &mut *regs };
    let block = regs.rcx;
    if !ptr_ok(block) {
        return;
    }
    LOOK_CALLS.with(|c| c.borrow_mut().push((regs.ret, block)));
    regs.ret = AFTER.load(Ordering::Relaxed) as u64;
}

pub(super) unsafe extern "C" fn look_returned(_rax: u64, slot: *mut u64) {
    let Some((ret, block)) = LOOK_CALLS.with(|c| c.borrow_mut().pop()) else {
        lost_return("look");
    };
    unsafe { *slot = ret };

    if is_radial_wheel_active() {
        return;
    }

    let (dx, dy) = gameinput::take_mouse_delta_for_block(block as usize);
    if dx == 0 && dy == 0 {
        return;
    }

    let _ = std::panic::catch_unwind(|| {
        let base = BASE.load(Ordering::Relaxed);
        let sens = gameinput::mouse_sensitivity();
        let invert_y = gameinput::mouse_invert_y();

        unsafe {
            let field = |at: usize| (block as *const u8).add(at).cast::<f32>().read_unaligned();
            let sx = look_scale(field(0x20), field(0x30));
            let sy = look_scale(field(0x24), field(0x34));

            let dh = -(dx as f32) * sens * sx;
            let dp = if invert_y { dy as f32 } else { -(dy as f32) } * sens * sy;

            let heading_ptr = (block as *mut u8).cast::<f32>();
            let pitch_ptr = (block as *mut u8).add(0x04).cast::<f32>();
            let cur_h = heading_ptr.read_unaligned();
            let cur_p = pitch_ptr.read_unaligned();
            let new_h = if cur_h.is_finite() { cur_h + dh } else { dh };
            let new_p = if cur_p.is_finite() { cur_p + dp } else { dp };
            heading_ptr.write_unaligned(new_h);
            pitch_ptr.write_unaligned(new_p);

            let now_ms = ((base + ENGINE_TIME_MS) as *const u32).read_unaligned();
            (block as *mut u8)
                .add(0x8c)
                .cast::<f32>()
                .write_unaligned(1.0);
            (block as *mut u8)
                .add(0x90)
                .cast::<u32>()
                .write_unaligned(now_ms);
            (block as *mut u8).add(0x94).write(1);
        }
    });
}

/// How much of the mouse one direction of the look takes. The title multiplies
/// a stick by two factors, its own speed and the one that slows the look in a
/// zoom. The mouse has its own speed, so it takes the second alone; where
/// either is zero the title has stopped the look, and no hand turns it.
fn look_scale(speed: f32, zoom: f32) -> f32 {
    if speed == 0.0 {
        0.0
    } else if zoom.is_finite() && (0.0..=2.0).contains(&zoom) {
        zoom
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::look_scale;

    #[test]
    fn a_look_the_title_has_stopped_does_not_turn() {
        assert_eq!((look_scale(4.0, 1.0), look_scale(0.2, 0.3)), (1.0, 0.3));
        assert_eq!((look_scale(4.0, 0.0), look_scale(0.0, 1.0)), (0.0, 0.0));
        assert_eq!(look_scale(4.0, 0.01), 0.01, "a strong zoom is slow, not at full speed");
        assert_eq!((look_scale(4.0, f32::NAN), look_scale(4.0, 90.0)), (1.0, 1.0));
    }
}
