//! Who sits where, read from the title's entities. The input thread asks, while
//! the title moves and frees them: every read is a guarded copy ([`peek`]).

use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum VehicleSeat {
    #[default]
    None,
    Driver,
    BoatDriver,
    AircraftPilot,
    Passenger,
}

impl VehicleSeat {
    pub(super) const ALL: [VehicleSeat; 5] =
        [VehicleSeat::None, VehicleSeat::Driver, VehicleSeat::BoatDriver, VehicleSeat::AircraftPilot, VehicleSeat::Passenger];
}

fn ecs_slot_ptr(ent_idx: usize, stride: usize, map: u64, pools: u64, comp_id: usize) -> Option<u64> {
    if ent_idx == INVALID_HANDLE_IDX as usize
        || !(1..=512).contains(&stride)
        || comp_id >= stride
        || !ptr_ok_u16(map)
        || !ptr_ok(pools)
    {
        return None;
    }
    let slot: u16 = peek(map + ((ent_idx * stride + comp_id) * 2) as u64)?;
    if slot == 0xffff {
        return None;
    }
    let [pool_base, elem_size]: [u64; 2] = peek(pools + (comp_id * 16) as u64)?;
    if !ptr_ok(pool_base) || !(1..=0x4_0000).contains(&elem_size) {
        return None;
    }
    let comp = pool_base.checked_add(u64::from(slot).checked_mul(elem_size)?)?;
    ptr_ok(comp).then_some(comp)
}

fn ped_ecs_comp(base: usize, ped_handle: u32, comp_id: usize) -> Option<u64> {
    if (ped_handle & 0x003e_0000) != 0x0006_0000 {
        return None;
    }
    let ent_idx = (ped_handle & INVALID_HANDLE_IDX) as usize;
    let stride: u32 = global(base, PED_COMP_STRIDE)?;
    ecs_slot_ptr(ent_idx, stride as usize, global(base, PED_COMP_MAP)?, global(base, PED_COMP_POOLS)?, comp_id)
}

fn is_entity(at: u64, kind: u8) -> bool {
    ptr_ok(at) && peek::<u8>(at + 0x30) == Some(kind)
}

fn ped_from_pool_ref(base: usize, ped_ref: u32) -> Option<u64> {
    let idx = ped_ref & INVALID_HANDLE_IDX;
    if idx == INVALID_HANDLE_IDX {
        return None;
    }
    let pool = [PED_POOL, ENTITY_POOL_PED].into_iter().find_map(|pool| peek_ptr((base + pool) as u64))?;
    let storage = peek_ptr(pool)?;
    let elem_size = u64::from(peek::<u32>(pool + 0x08)?);
    let flags_ptr = peek_ptr(pool + 0x28)?;
    let occ_mask: u32 = peek(pool + 0x30)?;
    if occ_mask == 0 || !(1..=0x4_0000).contains(&elem_size) {
        return None;
    }
    let flag: u32 = peek(flags_ptr + u64::from(idx) * 4)?;
    if (flag & occ_mask) != occ_mask || (flag & 0x07fe_0000) != (ped_ref & 0xfffe_0000) {
        return None;
    }
    let ped = storage.checked_add(u64::from(idx).checked_mul(elem_size)?)?;
    is_entity(ped, ENTITY_TYPE_PED).then_some(ped)
}

fn vehicle_ped_is_in(base: usize, ped_handle: u32) -> Option<u64> {
    let by_task = || {
        let comp47 = ped_ecs_comp(base, ped_handle, PED_COMP_VEHICLE)?;
        let flags: u32 = peek(comp47 + 0x10)?;
        let veh: u64 = peek(comp47 + 0x898)?;
        ((flags & PED_IN_VEHICLE_BIT) != 0 && is_entity(veh, ENTITY_TYPE_VEHICLE)).then_some(veh)
    };
    let by_other = || {
        let comp46 = ped_ecs_comp(base, ped_handle, PED_COMP_VEH_ALT)?;
        if peek::<u8>(comp46 + 0xdb2)? & 1 == 0 {
            return None;
        }
        peek(comp46 + 0xda0).filter(|&veh| is_entity(veh, ENTITY_TYPE_VEHICLE))
    };
    by_task().or_else(by_other)
}

fn veh_seat_comp(base: usize, veh_handle: u32) -> Option<u64> {
    if (veh_handle & 0x003e_0000) != 0x0004_0000 {
        return None;
    }
    let ent_idx = (veh_handle & INVALID_HANDLE_IDX) as usize;
    if ent_idx == INVALID_HANDLE_IDX as usize {
        return None;
    }
    let type_idx = ((veh_handle >> 17) & 0x1f) as usize;
    let reg = GLOBAL_COMP_REGISTRY + type_idx * GLOBAL_COMP_REG_STRIDE;
    let comp_slot: u8 = global(base, reg + VEH_SEAT_COMP_SLOT_OFF)?;
    if comp_slot == 0xff {
        return None;
    }
    let stride: u32 = global(base, reg + 0x14)?;
    ecs_slot_ptr(ent_idx, stride as usize, global(base, reg + 0x20)?, global(base, reg + 0x30)?, usize::from(comp_slot))
}

fn driver_of(base: usize, veh: u64) -> Option<u64> {
    let seat_mgr = veh_seat_comp(base, peek(veh + 0x9c)?)? + 0x40;
    let driver_seat: u8 = peek(seat_mgr)?;
    if driver_seat > 0x0f {
        return None;
    }
    ped_from_pool_ref(base, peek(seat_mgr + 0x44 + u64::from(driver_seat) * 4)?)
}

/// The type the vehicle's model names.
fn vehicle_type(veh: u64) -> Option<u32> {
    let veh_untagged = veh & !0x0f;
    if !ptr_ok(veh_untagged) {
        return None;
    }
    let model_info = peek_ptr(veh_untagged + 0x20)?;
    if peek::<u8>(model_info + 0x99)? & MODEL_TYPE_MASK != MODEL_TYPE_VEHICLE {
        return None;
    }
    peek(model_info + VEH_MODEL_TYPE_OFF)
}

/// The seat of whoever drives `veh`, by the kind its model names.
fn seat_of_driver(veh: u64) -> VehicleSeat {
    let Some(veh_type) = vehicle_type(veh) else {
        return VehicleSeat::Driver;
    };
    let is_in = |mask: u32| mask.checked_shr(veh_type).is_some_and(|m| m & 1 != 0);
    if is_in(VEH_TYPE_AIRCRAFT_MASK) {
        VehicleSeat::AircraftPilot
    } else if is_in(VEH_TYPE_BOAT_MASK) {
        VehicleSeat::BoatDriver
    } else {
        VehicleSeat::Driver
    }
}

pub(super) fn vehicle_seat_for_player(base: usize, local_player: u64) -> VehicleSeat {
    if !is_entity(local_player, ENTITY_TYPE_PED) {
        return VehicleSeat::None;
    }
    let Some(veh) = peek(local_player + 0x9c).and_then(|handle| vehicle_ped_is_in(base, handle)) else {
        return VehicleSeat::None;
    };
    if driver_of(base, veh) == Some(local_player) { seat_of_driver(veh) } else { VehicleSeat::Passenger }
}
