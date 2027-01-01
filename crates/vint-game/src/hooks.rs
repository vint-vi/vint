//! Exact-build sites for [seasonal weather](../../../docs/engineering/full-renderer.md#dynamic-weather-and-rain).
//! The installer also verifies each signature before changing any site.

/// A title function to detour.
#[derive(Debug, Clone, Copy)]
pub struct Function {
    /// Its offset in the image.
    pub rva: usize,
    /// Its first whole instructions, five bytes or more: what the detour's
    /// jump displaces. None is a relative branch or a branch's target.
    pub entry: &'static [u8],
    /// Offsets in `entry` of the 32-bit displacements of RIP-relative
    /// operands.
    pub rip_relative: &'static [usize],
}

/// A load in title code rewritten in place: its bytes and what they become
/// (the same length).
#[derive(Debug, Clone, Copy)]
pub struct Load {
    pub rva: usize,
    pub old: &'static [u8],
    pub new: &'static [u8],
}

const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// An unknown build must never inherit another image's offsets.
pub fn weather_for_build(blake3_hex: &str) -> Option<Weather> {
    BUILD.eq_ignore_ascii_case(blake3_hex).then_some(WEATHER)
}

const WEATHER: Weather = Weather {
    // `mov r8b, 1` -> `mov r8b, bl` inside SET_WEATHER_TYPE (honors bPersist=0 on overtime transitions).
    overtime_persist_patch: Load {
        rva: 0x3E9_5141,
        old: &[0x41, 0xB0, 0x01],
        new: &[0x41, 0x88, 0xD8],
    },
    // mov ecx, [rip + 0x06C8DCB6] (m_forceTypeIndex).
    clear_weather_persist: Function {
        rva: 0x3EB_8510,
        entry: &[0x8B, 0x0D, 0xB6, 0xDC, 0xC8, 0x06],
        rip_relative: &[2],
    },
    // push rsi; sub rsp, 20h.
    reset_weather_overrides: Function {
        rva: 0x3E8_FC40,
        entry: &[0x56, 0x48, 0x83, 0xEC, 0x20],
        rip_relative: &[],
    },
    // push r15, r14, r13.
    find_weather_in_season: Function {
        rva: 0x237_0A60,
        entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55],
        rip_relative: &[],
    },
    // push rsi, rdi, rbx; sub rsp, 40h.
    handoff_to_dynamic: Function {
        rva: 0x237_0C10,
        entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x40],
        rip_relative: &[],
    },
    // sub rsp, 38h; mov r8, rdx.
    eval_offset_hours: Function {
        rva: 0x237_0E40,
        entry: &[0x48, 0x83, 0xEC, 0x38, 0x49, 0x89, 0xD0],
        rip_relative: &[],
    },
    // mov edx, [rcx]; mov rax, [rip + 0x087D562F] (m_weatherSetsPtr).
    get_prev_day_pattern: Function {
        rva: 0x237_0F00,
        entry: &[0x8B, 0x11, 0x48, 0x8B, 0x05, 0x2F, 0x56, 0x7D, 0x08],
        rip_relative: &[5],
    },
    // push rsi; sub rsp, 50h.
    update_dynamic: Function {
        rva: 0x237_0F50,
        entry: &[0x56, 0x48, 0x83, 0xEC, 0x50],
        rip_relative: &[],
    },
    // push r14, rsi, rdi, rbx.
    update_overtime: Function {
        rva: 0x237_1B40,
        entry: &[0x41, 0x56, 0x56, 0x57, 0x53],
        rip_relative: &[],
    },
    // push rsi, rdi; sub rsp, 28h.
    weather_clock_save: Function {
        rva: 0x288_0CB0,
        entry: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28],
        rip_relative: &[],
    },
    // push rsi; sub rsp, 20h.
    weather_clock_load: Function {
        rva: 0x288_0D50,
        entry: &[0x56, 0x48, 0x83, 0xEC, 0x20],
        rip_relative: &[],
    },
    calls: WeatherCalls {
        lock_mutex: 0x000_4B40,
        unlock_mutex: 0x4D9_DAB0,
        condition_is_active: 0x00F_CE80,
        get_ms_per_game_min: 0x036_39B0,
        eval_dynamic_at_date: 0x158_12E0,
        set_weather_cycle_season: 0x237_0890,
        clear_forced_weather: 0x237_0E70,
        start_overtime_weather: 0x237_0EB0,
        find_segment_end_time: 0x237_1ED0,
        find_segment_start_time: 0x237_1F30,
        get_time_scale_for_tod: 0x434_5340,
        frac_day_to_hms: 0x4EB_B950,
        diff_seconds: 0x51A_CF50,
        add_seconds: 0x51A_CFB0,
        add_days: 0x51A_D0A0,
        epoch_seconds: 0x535_1DC0,
        days_since_year: 0x535_1DF0,
    },
    globals: WeatherGlobals {
        story_cond_slots: 0x9DF_7A28,
        story_cond_table_ptr: 0x9DF_7A30,
        script_mutex: 0xAAD_44E0,
        weather_mutex: 0xAB4_5E60,
        atmos_preset_mgr_ptr: 0x856_E340,
        on_mission_flag: 0x9E4_0E38,
        clock_paused_flag: 0x7F0_28B3,
        clock: 0xAB5_CDC0,
        frame_dt: 0xABB_EF4C,
        clock_time_scale: 0xAB4_9E78,
        day_offset: 0xAB4_6140,
        time_offset: 0xAB4_6144,
        over_type_idx: 0xAB4_61B0,
        over_dur_ms: 0xAB4_61B4,
        over_rem_ms: 0xAB4_61B8,
        release_dur: 0xAB4_61C0,
        persist_after_over: 0xAB4_61C5,
        release_pending: 0xAB4_61C6,
        hold_until_epoch_sec: 0xAB4_61C8,
        force_type_idx: 0xAB4_61CC,
        freeze_weather: 0xAB4_61D0,
        script_trans_prev: 0xAB4_61E8,
        script_trans_next: 0xAB4_61EC,
        override_type_idx: 0xAB4_6418,
        transition_frac: 0xAB4_651C,
        day_patterns_ptr: 0xAB4_6528,
        day_patterns_count: 0xAB4_6530,
        weather_sets_ptr: 0xAB4_6538,
        weather_set_count: 0xAB4_6540,
        active_cycle_idx: 0xAB4_6548,
        active_season_idx: 0xAB4_654C,
    },
    story_stages: [
        (0x9817_5B29, 3, 0),
        (0x47B0_3A5C, 2, 0),
        (0x35C1_167E, 1, 1),
        (0x63F7_F2EB, 1, 0),
        (0x0161_2DBB, 0, 1),
    ],
};

/// Dynamic weather progression and seasonal schedule fixes.
#[derive(Debug, Clone, Copy)]
pub struct Weather {
    pub overtime_persist_patch: Load,
    pub clear_weather_persist: Function,
    pub reset_weather_overrides: Function,
    pub find_weather_in_season: Function,
    pub handoff_to_dynamic: Function,
    pub eval_offset_hours: Function,
    pub get_prev_day_pattern: Function,
    pub update_dynamic: Function,
    pub update_overtime: Function,
    pub weather_clock_save: Function,
    pub weather_clock_load: Function,
    pub calls: WeatherCalls,
    pub globals: WeatherGlobals,
    pub story_stages: [(u32, u32, u32); 5],
}

#[derive(Debug, Clone, Copy)]
pub struct WeatherCalls {
    pub lock_mutex: usize,
    pub unlock_mutex: usize,
    pub condition_is_active: usize,
    pub get_ms_per_game_min: usize,
    pub eval_dynamic_at_date: usize,
    pub set_weather_cycle_season: usize,
    pub clear_forced_weather: usize,
    pub start_overtime_weather: usize,
    pub find_segment_end_time: usize,
    pub find_segment_start_time: usize,
    pub get_time_scale_for_tod: usize,
    pub frac_day_to_hms: usize,
    pub diff_seconds: usize,
    pub add_seconds: usize,
    pub add_days: usize,
    pub epoch_seconds: usize,
    pub days_since_year: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct WeatherGlobals {
    pub story_cond_slots: usize,
    pub story_cond_table_ptr: usize,
    pub script_mutex: usize,
    pub weather_mutex: usize,
    pub atmos_preset_mgr_ptr: usize,
    pub on_mission_flag: usize,
    pub clock_paused_flag: usize,
    pub clock: usize,
    pub frame_dt: usize,
    pub clock_time_scale: usize,
    pub day_offset: usize,
    pub time_offset: usize,
    pub over_type_idx: usize,
    pub over_dur_ms: usize,
    pub over_rem_ms: usize,
    pub release_dur: usize,
    pub persist_after_over: usize,
    pub release_pending: usize,
    pub hold_until_epoch_sec: usize,
    pub force_type_idx: usize,
    pub freeze_weather: usize,
    pub script_trans_prev: usize,
    pub script_trans_next: usize,
    pub override_type_idx: usize,
    pub transition_frac: usize,
    pub day_patterns_ptr: usize,
    pub day_patterns_count: usize,
    pub weather_sets_ptr: usize,
    pub weather_set_count: usize,
    pub active_cycle_idx: usize,
    pub active_season_idx: usize,
}

#[cfg(test)]
mod weather_tests {
    use super::*;

    #[test]
    fn weather_requires_the_complete_build_digest() {
        let digest = BUILD.to_ascii_uppercase();
        assert!(weather_for_build(&digest).is_some());
        for unknown in [&digest[..16], &format!("{digest}0"), &"0".repeat(64)] {
            assert!(weather_for_build(unknown).is_none());
        }
    }

    #[test]
    fn weather_hook_table_is_consistent() {
        let w =
            weather_for_build("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93")
                .expect("the build's weather entry");
        assert_eq!(
            w.overtime_persist_patch.old.len(),
            w.overtime_persist_patch.new.len()
        );
        assert_eq!(w.overtime_persist_patch.old, &[0x41, 0xB0, 0x01]);
        assert_eq!(w.overtime_persist_patch.new, &[0x41, 0x88, 0xD8]);

        // CLEAR_WEATHER_TYPE_PERSIST loads force_type_idx at entry+2.
        let disp =
            i32::from_le_bytes(w.clear_weather_persist.entry[2..6].try_into().unwrap()) as isize;
        let target = (w.clear_weather_persist.rva + 6).wrapping_add_signed(disp);
        assert_eq!(target, w.globals.force_type_idx);

        // GetPrevDayPattern loads weather_sets_ptr at entry+5.
        let disp =
            i32::from_le_bytes(w.get_prev_day_pattern.entry[5..9].try_into().unwrap()) as isize;
        let target = (w.get_prev_day_pattern.rva + 9).wrapping_add_signed(disp);
        assert_eq!(target, w.globals.weather_sets_ptr);
    }
}
