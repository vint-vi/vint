// VINT, 2026-12-30. Keep mouse movement, keys and their emulated pad actions out of controller-only play.
use enginehook_telemetry::entry::{Area, table as timed_table};

use super::*;

#[derive(PartialEq)]
pub(super) enum Value {
    Mouse(MouseState),
    Pad(PadState),
    Keys(Vec<KeyState>),
}

#[repr(C)]
pub struct Reading {
    pub(super) vtable: &'static Table<33>,
    pub(super) refs: AtomicU32,
    pub(super) device: *const Device,
    pub(super) sequence: u64,
    pub(super) timestamp: u64,
    pub(super) value: Value,
}

/// One poll's value for a device, borrowed: the keys stay in the hub's
/// buffer and are copied into a reading only when they changed.
#[derive(Clone, Copy)]
pub(super) enum Sample<'a> {
    Mouse(MouseState),
    Pad(PadState),
    Keys(&'a [KeyState]),
}

impl Sample<'_> {
    fn matches(self, value: &Value) -> bool {
        match (self, value) {
            (Sample::Mouse(a), Value::Mouse(b)) => a == *b,
            (Sample::Pad(a), Value::Pad(b)) => a == *b,
            (Sample::Keys(a), Value::Keys(b)) => a == &b[..],
            _ => false,
        }
    }

    /// Whether a confirm input went down from `previous` (a press edge of
    /// what a start screen accepts: pad A or Start, keyboard Enter or Space,
    /// the keys the fallback pad maps to A). Other keys, releases, sticks,
    /// triggers and mouse samples are not: a key the screen ignores must
    /// not arm the boot stall.
    pub(super) fn pressed(self, previous: Option<&Value>) -> bool {
        const CONFIRM_BUTTONS: u32 = A | MENU;
        const CONFIRM_KEYS: [u8; 2] = [0x0D, 0x20];
        let confirm = |k: &KeyState| CONFIRM_KEYS.contains(&k.virtual_key);
        match (self, previous) {
            (Sample::Pad(a), Some(Value::Pad(b))) => a.buttons & !b.buttons & CONFIRM_BUTTONS != 0,
            (Sample::Pad(a), _) => a.buttons & CONFIRM_BUTTONS != 0,
            (Sample::Keys(a), Some(Value::Keys(b))) => {
                a.iter().filter(|k| confirm(k)).any(|k| !b.iter().any(|o| o.virtual_key == k.virtual_key))
            }
            (Sample::Keys(a), _) => a.iter().any(confirm),
            (Sample::Mouse(_), _) => false,
        }
    }

    fn owned(self) -> Value {
        match self {
            Sample::Mouse(m) => Value::Mouse(m),
            Sample::Pad(p) => Value::Pad(p),
            Sample::Keys(k) => Value::Keys(k.to_vec()),
        }
    }
}

impl Reading {
    pub(super) fn kind(&self) -> u32 {
        match self.value {
            Value::Mouse(_) => MOUSE_KIND,
            Value::Pad(_) => GAMEPAD_KIND,
            Value::Keys(_) => KEYBOARD_KIND,
        }
    }
}

pub(super) struct Ref(pub(super) NonNull<Reading>);

/// The hub's own reference to a reading in a slot's history.
///
/// A reading is a COM object: the hub holds one reference while it is in the
/// history, every reading handed to the title holds another, and the last
/// `Release` (the title's, or this `Ref`'s drop on eviction) frees it in
/// `reading_release`. The box is only turned into a raw pointer here.
impl Ref {
    pub(super) fn new(reading: Reading) -> Ref {
        // SAFETY: `Box::into_raw` never returns null.
        Ref(unsafe { NonNull::new_unchecked(Box::into_raw(Box::new(reading))) })
    }

    pub(super) fn share(&self) -> *const Reading {
        reading_add_ref(self.0.as_ptr());
        self.0.as_ptr()
    }
}

impl Deref for Ref {
    type Target = Reading;
    fn deref(&self) -> &Reading {
        unsafe { self.0.as_ref() }
    }
}

impl Drop for Ref {
    fn drop(&mut self) {
        reading_release(self.0.as_ptr());
    }
}

pub(super) type DeviceCallback = extern "system" fn(u64, *mut c_void, *const Device, u64, u32, u32);

#[derive(Clone, Copy)]
pub(super) struct Registration {
    pub(super) token: u64,
    pub(super) device: usize,
    pub(super) kind: u32,
    pub(super) status: u32,
    pub(super) context: usize,
    pub(super) callback: DeviceCallback,
}

impl Registration {
    pub(super) fn matches(&self, devices: &[Device; DEVICES], index: usize) -> bool {
        kind(index) & self.kind != 0
            && (self.device == 0 || self.device == &devices[index] as *const Device as usize)
    }

    pub(super) fn event(
        &self,
        device: usize,
        timestamp: u64,
        current: u32,
        previous: u32,
    ) -> Event {
        Event {
            registration: *self,
            device,
            timestamp,
            current,
            previous,
        }
    }
}

pub(super) struct Event {
    pub(super) registration: Registration,
    pub(super) device: usize,
    pub(super) timestamp: u64,
    pub(super) current: u32,
    pub(super) previous: u32,
}

#[derive(Default)]
pub(super) struct Slot {
    pub(super) connected: bool,
    pub(super) sequence: u64,
    pub(super) history: VecDeque<Ref>,
}

/// What the poll and the callback registry share; the readings themselves
/// live in `Hub::slots` so the title's reads never wait on this lock.
pub(super) struct State {
    pub(super) callbacks: Vec<Registration>,
    pub(super) pending: Vec<Event>,
    pub(super) running: Vec<(u64, ThreadId)>,
    pub(super) look: MouseLook,
    pub(super) shown_input: [bool; PADS],
}

pub struct Hub {
    pub(super) object: Object,
    pub(super) devices: [Device; DEVICES],
    pub(super) source: Mutex<Box<dyn Source>>,
    /// The keys one poll reads; reused so polling allocates nothing.
    pub(super) keys: Mutex<Vec<KeyState>>,
    /// The pads at the F10 menu.
    pub(super) menu_pads: Mutex<menu_pad::MenuPads>,
    pub(super) one_pad: bool,
    pub(super) state: Mutex<State>,
    /// Device histories. The title's reading queries take it shared; only
    /// the poll writes it, always after `state` (one lock order).
    pub(super) slots: RwLock<[Slot; DEVICES]>,
    /// One bit per connected device, stored under the `slots` write lock, so
    /// `GetDeviceStatus` and `FindDeviceFromId` read it without a lock.
    pub(super) connected: AtomicU32,
    /// The motors the title asked for last, per device ([`Motors::packed`]).
    /// The host write stays off the title thread, on the poll's; a newer
    /// request replaces an unsent one.
    pub(super) rumble: [AtomicU64; DEVICES],
    /// What the poll wrote last, per device, and to which host slots: a
    /// request that changes nothing is not written again.
    pub(super) rumble_sent: [AtomicU64; DEVICES],
    pub(super) rumble_slots: AtomicU32,
    /// Polls counted, and the batteries this hub last noted, per host slot.
    pub(super) battery_polls: AtomicU32,
    pub(super) battery_slots: AtomicU32,
    pub(super) battery_noted: [AtomicU32; PADS],
    pub(super) returned: Condvar,
}

/// Takes an input lock. A panic while it was held leaves plain values that
/// are still usable, so input carries on; the first such lock is logged.
pub(super) fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| {
        poisoned("input state");
        e.into_inner()
    })
}

/// `unwrap_or_else` for an input lock: keeps the values, logs once.
pub(super) fn kept<G>(error: PoisonError<G>) -> G {
    poisoned("input state");
    error.into_inner()
}

pub(super) fn poisoned(what: &'static str) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!(
            what,
            "an input lock was poisoned by a panic; its last values are kept"
        );
    }
}

unsafe impl Send for Hub {}
unsafe impl Sync for Hub {}

pub(super) static START: LazyLock<Instant> = LazyLock::new(Instant::now);

pub(super) fn now() -> u64 {
    START.elapsed().as_micros() as u64
}

/// Whether the main menu is up, for a player: a run whose input comes from a
/// script or a tape has nobody to wait.
#[cfg(windows)]
fn main_menu() -> bool {
    static SCRIPTED: LazyLock<bool> = LazyLock::new(|| {
        ["ENGINEHOOK_KEYS", "ENGINEHOOK_KEYS_FILE", "ENGINEHOOK_INPUT_REPLAY"].iter().any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()))
    });
    !*SCRIPTED && crate::mousehook::is_main_menu()
}

#[cfg(not(windows))]
fn main_menu() -> bool {
    false
}

/// Whether the player asks the main menu not to wait for the pipelines: B on a
/// pad or Backspace, and not for the F10 menu. The key is read by itself and
/// only while the title is held: its other keys are muted then.
fn skips(pads: &[Option<PadState>; PADS]) -> bool {
    if !enginehook_contract::menu_hold::held() || enginehook_settings::hub::menu_open() {
        return false;
    }
    #[cfg(windows)]
    if super::host::skip_key_down() {
        return true;
    }
    pads.iter().flatten().any(|pad| pad.buttons & B != 0)
}

pub fn monotonic_us() -> u64 {
    now()
}

impl Hub {
    pub(super) fn new(source: Box<dyn Source>, one_pad: bool) -> &'static Hub {
        let hub = Box::into_raw(Box::new(Hub {
            object: Object {
                vtable: timed_table(Area::Input, &INPUT),
                hub: std::ptr::null(),
            },
            devices: std::array::from_fn(Device::new),
            source: Mutex::new(source),
            keys: Mutex::new(Vec::new()),
            menu_pads: Mutex::default(),
            one_pad,
            state: Mutex::new(State {
                callbacks: Vec::new(),
                pending: Vec::new(),
                running: Vec::new(),
                look: MouseLook::default(),
                shown_input: [false; PADS],
            }),
            slots: RwLock::new(Default::default()),
            connected: AtomicU32::new(0),
            rumble: Default::default(),
            rumble_sent: Default::default(),
            rumble_slots: AtomicU32::new(0),
            battery_polls: AtomicU32::new(0),
            battery_slots: AtomicU32::new(0),
            battery_noted: Default::default(),
            returned: Condvar::new(),
        }));
        unsafe {
            (*hub).object.hub = hub;
            for device in &mut (*hub).devices {
                device.hub = hub;
            }
            &*hub
        }
    }

    /// Which device of this hub's block a pointer names.
    ///
    /// O(1): one range and stride test over the contiguous `Device` array,
    /// then the device's own `hub` back-pointer. A pointer outside the block
    /// is never dereferenced; one inside it is the start of a `Device` this
    /// hub published.
    pub(super) fn classify(&self, device: *const c_void) -> PadDevice {
        let base = self.devices.as_ptr() as usize;
        let Some(index) = block_index(device as usize, base, size_of::<Device>(), DEVICES) else {
            return PadDevice::Foreign;
        };
        // SAFETY: `index` proves the pointer is the start of one of this
        // hub's contiguous `Device`s, so reading its `hub` back-pointer at
        // `+0x8` stays inside the block.
        let hub = unsafe { *(device as *const usize).add(1) };
        device_owner(index, hub == self as *const Hub as usize)
    }

    pub(super) fn start(source: Box<dyn Source>) -> &'static Hub {
        let hub = Hub::new(source, one_pad());
        hub.poll();
        let started = std::thread::Builder::new().name("eh-input-hub".into()).spawn(move || {
            loop {
                std::thread::sleep(POLL);
                hub.poll();
            }
        });
        if let Err(error) = started {
            tracing::warn!(%error, "input is read once only: the poll thread could not start");
        }
        hub
    }

    pub(super) fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    pub(super) fn slots(&self) -> RwLockReadGuard<'_, [Slot; DEVICES]> {
        self.slots.read().unwrap_or_else(|e| {
            poisoned("input readings");
            e.into_inner()
        })
    }

    pub(super) fn is_connected(&self, index: usize) -> bool {
        self.connected.load(Ordering::Acquire) & (1 << index) != 0
    }

    /// Turns one poll's host values into readings and device events.
    pub(super) fn publish(
        &self,
        routing: InputRouting,
        pads: [Option<PadState>; PADS],
        keys: &[KeyState],
        mouse: Option<MouseState>,
        overlay: PadOverlay,
    ) -> Vec<Event> {
        let mut state = self.state();
        let mut slots = self.slots.write().unwrap_or_else(|e| {
            poisoned("input readings");
            e.into_inner()
        });
        let events = state.poll(
            &mut slots,
            &self.devices,
            routing,
            pads,
            keys,
            mouse,
            overlay,
        );
        let mask = slots
            .iter()
            .enumerate()
            .fold(0, |mask, (i, slot)| mask | u32::from(slot.connected) << i);
        self.connected.store(mask, Ordering::Release);
        events
    }

    /// Records the title's rumble request for the poll thread.
    pub(super) fn request_rumble(&self, index: usize, motors: Motors) {
        self.rumble[index].store(motors.packed(), Ordering::Release);
    }

    /// Writes the motors that are to change. `present` is which host slots
    /// answered this poll: the one pad rumbles all of them. While the source
    /// is quiet (window not in front, pause) every motor rests, whatever the
    /// title asked, and runs again afterwards. A pad that came knows nothing
    /// of what was written before it, so running motors are written again.
    pub(super) fn send_rumble(&self, source: &mut dyn Source, present: [bool; PADS]) {
        let asked: [u64; DEVICES] = std::array::from_fn(|index| self.rumble[index].load(Ordering::Acquire));
        let quiet = asked.iter().any(|&motors| motors != 0) && source.quiet();
        let slots = (0..PADS).filter(|&slot| present[slot]).fold(0, |all, slot| all | 1 << slot);
        let came = slots & !self.rumble_slots.swap(slots, Ordering::AcqRel) != 0;
        for (index, asked) in asked.into_iter().enumerate() {
            let now = if quiet { 0 } else { asked };
            let before = self.rumble_sent[index].swap(now, Ordering::AcqRel);
            if now == before && !(came && now != 0) {
                continue;
            }
            let motors = Motors::unpacked(now);
            enginehook_telemetry::count!(super::INPUT_RUMBLE);
            if self.one_pad {
                for slot in (0..PADS).filter(|&slot| present[slot]) {
                    source.rumble(slot, motors);
                }
            } else {
                source.rumble(index, motors);
            }
        }
    }

    /// Hands each pad that answered the orders of its player: a title with
    /// one pad orders all of them as the first player. The pads write only
    /// what changed. While the source is quiet (window not in front, pause)
    /// the triggers are free, whatever was ordered, and held again after;
    /// the source is asked only while an effect holds a trigger.
    pub(super) fn send_orders(&self, source: &mut dyn Source, present: [bool; PADS]) {
        let mut quiet = None;
        for slot in (0..PADS).filter(|&slot| present[slot]) {
            let player = if self.one_pad { 0 } else { slot };
            let mut orders = enginehook_pads::orders::now(player);
            if orders.holds_a_trigger() && *quiet.get_or_insert_with(|| source.quiet()) {
                orders = orders.at_rest();
            }
            source.orders(slot, orders);
        }
    }

    /// Every [`battery::EVERY`] polls, and when a pad comes or goes, notes
    /// the battery of each pad that answered, for the title's question and
    /// the performance panel; a level that did not change is not stored again.
    pub(super) fn note_batteries(&self, source: &mut dyn Source, present: [bool; PADS]) {
        let slots = (0..PADS).filter(|&slot| present[slot]).fold(0, |all, slot| all | 1 << slot);
        let same = self.battery_slots.swap(slots, Ordering::Relaxed) == slots;
        if self.battery_polls.fetch_add(1, Ordering::Relaxed) % battery::EVERY != 0 && same {
            return;
        }
        for slot in 0..PADS {
            let now = if present[slot] { source.battery(slot) } else { None };
            let packed = now.map_or(0, battery::Battery::packed);
            if self.battery_noted[slot].swap(packed, Ordering::Relaxed) != packed {
                enginehook_pads::battery::set(slot, now);
            }
        }
    }

    pub(super) fn poll(&self) {
        #[cfg(windows)]
        crate::mousehook::look();
        let mut keys = lock(&self.keys);
        keys.clear();
        let (pads, mouse, overlay, scripted, menu_taken) = {
            let mut source = lock(&self.source);
            let mut pads: [_; PADS] = std::array::from_fn(|slot| source.pad(slot));
            self.send_rumble(&mut **source, pads.map(|pad| pad.is_some()));
            self.send_orders(&mut **source, pads.map(|pad| pad.is_some()));
            self.note_batteries(&mut **source, pads.map(|pad| pad.is_some()));
            padtape::apply(&mut pads);
            let scripted = false;
            let held = enginehook_contract::menu_hold::poll(now() / 1000, main_menu(), skips(&pads));
            if held {
                enginehook_contract::menu_hold::note_pad(super::last_used() == super::LastUsed::Pad);
            }
            let menu_taken = lock(&self.menu_pads).step(&mut pads, held);
            // Only publish buttons available to the game. A settings-menu
            // poll, including the closing press, leaves the bridge neutral.
            let held =
                menu_share::exchange(pads.iter().flatten().fold(0, |all, p| all | p.buttons));
            for pad in pads.iter_mut().flatten() {
                pad.buttons &= !held;
            }
            source.keys(&mut keys);
            let mouse = source.mouse();
            let overlay = source.overlay(&pads, &keys);
            (pads, mouse, overlay, scripted, menu_taken)
        };
        let routing = InputRouting {
            one_pad: self.one_pad,
            pads_only: pads_only(),
            menu_open: menu_taken || enginehook_settings::hub::menu_open(),
            scripted,
        };
        enginehook_telemetry::count!(super::INPUT_POLL);
        let events = self.publish(routing, pads, &keys, mouse, overlay);
        drop(keys);
        self.deliver(events);
    }

    pub(super) fn deliver(&self, events: Vec<Event>) {
        let me = std::thread::current().id();
        for e in events {
            let r = e.registration;
            {
                let mut state = self.state();
                if !state.callbacks.iter().any(|c| c.token == r.token) {
                    continue;
                }
                state.running.push((r.token, me));
            }
            (r.callback)(
                r.token,
                r.context as *mut c_void,
                &self.devices[e.device],
                e.timestamp,
                e.current,
                e.previous,
            );
            let mut state = self.state();
            if let Some(i) = state.running.iter().position(|&x| x == (r.token, me)) {
                state.running.swap_remove(i);
            }
            self.returned.notify_all();
        }
    }

    pub(super) fn index(&self, device: *const Device) -> Option<usize> {
        self.devices.iter().position(|d| std::ptr::eq(d, device))
    }
}

pub(super) struct InputRouting {
    pub(super) one_pad: bool,
    pub(super) pads_only: bool,
    pub(super) menu_open: bool,
    pub(super) scripted: bool,
}

impl State {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn poll(
        &mut self,
        slots: &mut [Slot; DEVICES],
        devices: &[Device; DEVICES],
        routing: InputRouting,
        pads: [Option<PadState>; PADS],
        keys: &[KeyState],
        mouse: Option<MouseState>,
        overlay: PadOverlay,
    ) -> Vec<Event> {
        let now = now();
        let mut events = std::mem::take(&mut self.pending);
        // Filtering only exposed devices still let mouse look, fallback
        // keys and the synthetic overlay through the merged controller.
        let (keys, visible_mouse, overlay) = if routing.pads_only {
            (&[][..], None, PadOverlay::default())
        } else if routing.menu_open {
            // Preserve mouse connection and coordinates, but do not let a
            // keyboard fallback or a synthetic pad bypass the menu mask.
            let neutral = mouse.map(|m| MouseState { buttons: 0, ..m });
            (&[][..], neutral, PadOverlay::default())
        } else {
            (keys, mouse, overlay)
        };
        let look = self.look.pad(
            visible_mouse.filter(|_| !routing.menu_open && !routing.scripted),
            &LOOK,
        );
        self.update(
            slots,
            devices,
            MOUSE,
            visible_mouse.map(Sample::Mouse),
            now,
            &mut events,
        );
        let base_fallback = overlay.typed.unwrap_or_else(|| fallback_for_seat(keys, overlay.seat));
        if routing.one_pad {
            let pad = pads
                .into_iter()
                .flatten()
                .fold(merged(merged(base_fallback, look), overlay.pad), merged);
            let pad = apply_trigger_overrides(pad, overlay.lt_override, overlay.rt_override);
            self.update(
                slots,
                devices,
                FALLBACK,
                Some(Sample::Pad(pad)),
                now,
                &mut events,
            );
            self.update(
                slots,
                devices,
                KEYBOARD,
                (!routing.pads_only).then_some(Sample::Keys(keys)),
                now,
                &mut events,
            );
            return events;
        }
        let mut any_pad = false;
        let mut first_merged = false;
        for (slot, pad) in pads.into_iter().enumerate() {
            let pad = match pad {
                Some(pad) => {
                    if pad != PadState::default() {
                        self.shown_input[slot] = true;
                    }
                    self.shown_input[slot].then_some(pad)
                }
                None => {
                    self.shown_input[slot] = false;
                    None
                }
            };
            any_pad |= pad.is_some();
            let pad = pad.map(|p| {
                if !first_merged {
                    first_merged = true;
                    apply_trigger_overrides(
                        merged(p, overlay.pad),
                        overlay.lt_override,
                        overlay.rt_override,
                    )
                } else {
                    p
                }
            });
            self.update(slots, devices, slot, pad.map(Sample::Pad), now, &mut events);
        }
        let fallback = (!any_pad).then(|| {
            Sample::Pad(apply_trigger_overrides(
                merged(merged(base_fallback, look), overlay.pad),
                overlay.lt_override,
                overlay.rt_override,
            ))
        });
        self.update(slots, devices, FALLBACK, fallback, now, &mut events);
        self.update(
            slots,
            devices,
            KEYBOARD,
            (!routing.pads_only).then_some(Sample::Keys(keys)),
            now,
            &mut events,
        );
        events
    }

    pub(super) fn update(
        &self,
        slots: &mut [Slot; DEVICES],
        devices: &[Device; DEVICES],
        index: usize,
        value: Option<Sample<'_>>,
        now: u64,
        events: &mut Vec<Event>,
    ) {
        if index == FALLBACK {
            // The one-pad device's value is the only thing the native seam
            // cannot recompose from a host device; publish it so the seam can
            // answer that poll without entering the HLE reading path.
            MERGED.publish(match &value {
                Some(Sample::Pad(pad)) => Some(pad),
                _ => None,
            });
        }
        let slot = &mut slots[index];
        let was = slot.connected;
        slot.connected = value.is_some();
        if let Some(value) = value
            && (!was || slot.history.back().is_none_or(|r| !value.matches(&r.value)))
        {
            // A confirm press is input for the stall watchdog: a title
            // waiting for a key is not stalled until one arrives unanswered.
            if value.pressed(slot.history.back().filter(|_| was).map(|r| &r.value)) {
                enginehook_contract::progress::note(enginehook_contract::progress::Signal::Input);
            }
            slot.sequence += 1;
            if slot.history.len() == HISTORY {
                slot.history.pop_front();
            }
            slot.history.push_back(Ref::new(Reading {
                vtable: timed_table(Area::Input, &READING),
                refs: AtomicU32::new(1),
                device: &devices[index],
                sequence: slot.sequence,
                timestamp: now,
                value: value.owned(),
            }));
        }
        if was != slot.connected {
            tracing::info!(device = index, connected = !was, "input device");
            let (current, previous) = if was {
                (0, STATUS_CONNECTED)
            } else {
                (STATUS_CONNECTED, 0)
            };
            events.extend(
                self.callbacks
                    .iter()
                    .filter(|r| r.matches(devices, index) && r.status & STATUS_CONNECTED != 0)
                    .map(|r| r.event(index, now, current, previous)),
            );
        }
    }
}
