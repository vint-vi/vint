//! The frame pools' layout without pools 4 and 5 and the instance constants
//! pool, what the three get instead, and the code that sends the records of the
//! batches the card culls to pool 5.

use super::arena_census::{POOLS, TURNS};
use enginehook_seam::place_code;
use enginehook_seam::sitetable::SiteTable;

use super::arena_rows::{self, BATCH_POOL_SITES, Form, SEAM_NODES};
use super::frame_pools::{
    BATCHES_SIZE, CONSTANTS_SIZE, COUNT_READ, COUNT_STUB, LISTS_SIZE, MAX_SCALE, POOL_1, POOL_5, Parts, Places, R4_REST, R4_SIZE,
    RECORDS_STUB, Spot, Tables, lay_out,
};
use super::regions::{self, Layout};

const LISTS: u64 = 16 << 20;
const CONSTANTS: u64 = 90 << 20;
const R4: u64 = 54 << 20;
const BATCHES: u64 = 8 << 20;
/// What leaves R4: pools 4 and 5 and the constants pool of the title's own
/// size, and its unused end.
const MOVED: u64 = 44 << 20;
/// Where the card memory starts in the buffer, with the sizes below.
const CARD: u64 = 0x821_0000;
const PLACES: Places = Places {
    lists: Spot { cpu: 0x7_0000_0000, offset: CARD },
    constants: Spot { cpu: 0x7_0100_0000, offset: CARD + LISTS },
    batches: Spot { cpu: 0x7_06A0_0000, offset: CARD + LISTS + CONSTANTS },
    r4: R4,
    moved: MOVED,
};

fn parts() -> Parts {
    Parts::new(16384, 18432, 5).and_then(|parts| parts.with_batches(1024, 8192, 8192)).unwrap()
}

#[derive(Default)]
struct Title {
    starts: [[u64; TURNS]; POOLS],
    sizes: [u32; POOLS],
    cursors: [u64; POOLS],
    offsets: [u32; POOLS],
    current: [u64; POOLS],
    r4_size: u64,
    config: [u32; 8],
}

impl Title {
    fn new() -> Box<Self> {
        Box::new(Self { r4_size: R4, config: [0, 18432, 2560, 10240, 16384, 1024, 0, 18432], ..Self::default() })
    }

    fn tables(&mut self) -> Tables {
        Tables {
            starts: (&raw mut self.starts) as usize,
            sizes: (&raw mut self.sizes) as usize,
            cursors: (&raw mut self.cursors) as usize,
            offsets: (&raw mut self.offsets) as usize,
            current: (&raw mut self.current) as usize,
            r4_size: (&raw mut self.r4_size) as usize,
            layout: 0,
            constants_set_up: 0,
            parts: parts(),
        }
    }
}

#[test]
fn the_title_lays_out_the_rest_and_each_pool_gets_its_place() {
    let mut title = Title::new();
    let tables = title.tables();
    let config = (&raw mut title.config).cast::<u32>();
    let (mut seen, mut constants) = (None, None);
    // SAFETY: the boxed tables above, of the title's shapes, on this thread.
    let done = unsafe {
        let title_layout = |config: *mut u32| {
            let moved = [4, 5, 7].map(|at| config.add(at).read());
            seen = Some((moved, config.add(1).read(), (tables.r4_size as *const u64).read()));
            // The title fills every pool's row, pools 4 and 5's with nothing.
            (tables.starts as *mut u64).add(3 * TURNS).write(77);
            (tables.sizes as *mut u32).add(3).write(10 << 20);
        };
        lay_out(&tables, PLACES, config, title_layout, |at, bytes| constants = Some((at, bytes)))
    };
    assert_eq!(done, Ok(()));
    assert_eq!(seen, Some(([0; 3], 18432, R4 - MOVED)), "laid out without the three against the RAM of R4");
    assert_eq!([4, 5, 7].map(|at| title.config[at]), [16384, 1024, 18432], "the title's config is as it was");
    assert_eq!(constants, Some((PLACES.constants.cpu, CONSTANTS)));
    let Spot { cpu, offset } = PLACES.lists;
    assert_eq!(title.starts[4], [cpu as u64, 0, 0]);
    assert_eq!((title.current[4], title.offsets[4]), (cpu as u64, offset as u32));
    assert_eq!((title.sizes[4], title.cursors[4]), (LISTS as u32, LISTS << 32));
    // Pool 5 turns over two buffers, one after the other.
    let Spot { cpu, offset } = PLACES.batches;
    assert_eq!(title.starts[5], [cpu as u64, cpu as u64 + BATCHES, 0]);
    assert_eq!((title.current[5], title.offsets[5]), (cpu as u64, offset as u32));
    assert_eq!((title.sizes[5], title.cursors[5]), (BATCHES as u32, BATCHES << 32));
    assert_eq!((title.starts[3][0], title.sizes[3]), (77, 10 << 20), "the other pools are the title's");
}

#[test]
fn another_pool_or_another_r4_is_refused_before_the_title_runs() {
    let mut title = Title::new();
    title.config[4] = 8192;
    let tables = title.tables();
    let config = (&raw mut title.config).cast::<u32>();
    // SAFETY: as above.
    let run = || unsafe { lay_out(&tables, PLACES, config, |_| panic!("laid out"), |_, _| panic!("set up")) };
    assert_eq!(run(), Err((LISTS_SIZE, 8192 << 10)));
    // SAFETY: the boxed config above, on this thread.
    let set = |at: usize, kib: u32| unsafe { config.add(at).write(kib) };
    set(4, 16384);
    set(7, 20480);
    assert_eq!(run(), Err((CONSTANTS_SIZE, 20480 << 10)));
    set(7, 18432);
    set(5, 2048);
    assert_eq!(run(), Err((BATCHES_SIZE, 2048 << 10)));
    set(5, 1024);
    // More draw resource records than R4 still holds.
    let most = ((R4 - MOVED) / 48) as u32;
    set(6, most);
    assert_eq!(run(), Err((R4_REST, u64::from(most) * 48)));
    set(6, 0);
    // SAFETY: the boxed size above; as after a first layout.
    unsafe { (tables.r4_size as *mut u64).write(R4 - MOVED) };
    assert_eq!(run(), Err((R4_SIZE, R4 - MOVED)));
}

#[test]
fn the_parts_are_whole_granules_and_scale_within_the_rounding() {
    let parts = parts();
    assert_eq!((parts.lists, parts.configured, parts.constants), (LISTS, 18 << 20, CONSTANTS));
    assert_eq!((parts.batches_configured, parts.batches, parts.spare), (1 << 20, BATCHES, 8 << 20));
    assert_eq!((parts.moved(), parts.card()), (MOVED, LISTS + CONSTANTS + 2 * BATCHES));
    for (configured, kib, spare) in [(0, 8192, 8192), (1024, 0, 0), (1024, 8193, 0), (1024, 8192, 1), (1024, 0x20_0000, 0)] {
        assert_eq!(parts.with_batches(configured, kib, spare), None, "{configured} {kib} {spare}");
    }
    assert_eq!(MAX_SCALE, 16);
    for (lists, kib, scale) in [(0, 18432, 5), (1, 18432, 5), (16384, 0, 5), (16384, 1, 5), (16384, 18432, 0), (16384, 18432, 17), (64, 0x20_0000, 1)] {
        assert_eq!(Parts::new(lists, kib, scale), None, "{lists} {kib} {scale}");
    }
}

#[test]
fn the_regions_give_up_what_the_card_takes_and_name_a_shape_that_cannot() {
    // Sizes as the title's: R1..R5.
    let title = [0x140_0000, 0x10_0000, 27 << 20, R4, 93 << 20];
    let layout = Layout::carved(title, &parts()).unwrap();
    let card = LISTS + CONSTANTS + 2 * BATCHES;
    assert_eq!((layout.sizes[3], layout.card), (R4 - MOVED, card));
    let plan = layout.plan().unwrap();
    assert_eq!((plan.ram(), plan.video()), ((130 << 20) + regions::TAIL, card));
    assert_eq!(plan.buffer(), layout.engine_arena());
    assert_eq!(title.iter().sum::<u64>() + regions::TAIL - plan.ram_heap(), MOVED, "of the title's own RAM");
    let places = layout.places(0x7_0000_0000, title[3], &parts());
    assert_eq!(places, PLACES);
    // R4 smaller than what leaves it.
    let mut small = title;
    small[3] = 43 << 20;
    assert_eq!(Layout::carved(small, &parts()), Err(regions::R4_PARTS));
    // The card memory lies in the buffer, so it counts for the title's offsets.
    let mut long = title;
    long[4] = 98 << 20;
    assert_eq!(Layout::carved(long, &parts()), Err(regions::OFFSET_RANGE));
}

fn tests_near() {}

/// The records' stub picks the pool by the bit the title set in the batch.
#[test]
fn a_batch_the_card_culls_takes_its_records_from_pool_5() {
    // push r14; mov r14, rcx; call the stub behind; mov eax, r8d; pop r14; ret.
    let mut code = vec![0x41, 0x56, 0x49, 0x89, 0xCE, 0xE8, 6, 0, 0, 0, 0x44, 0x89, 0xC0, 0x41, 0x5E, 0xC3];
    code.extend(RECORDS_STUB);
    let at = place_code(tests_near as *const () as usize, &code).expect("a page");
    // SAFETY: the code just placed keeps the calling convention and reads the
    // batch below.
    let pool: extern "system" fn(*const u8) -> u32 = unsafe { std::mem::transmute(at) };
    let mut batch = [0u8; 0xA8];
    for (flags, expected) in [(0, 5), (4, 1), (0xFB, 5), (0xFF, 1)] {
        batch[0xA4] = flags;
        assert_eq!(pool(batch.as_ptr()), expected, "{flags:#x}");
    }
}

/// The count's stub reads what the title copied into the record, not the
/// record.
#[test]
fn the_instance_count_comes_from_the_batch() {
    // push rsi; push rbp; push r13; mov rsi, rcx; mov rbp, rdx; mov r13, r8;
    // call the stub behind; pop r13; pop rbp; pop rsi; ret.
    let mut code = vec![0x56, 0x55, 0x41, 0x55, 0x48, 0x89, 0xCE, 0x48, 0x89, 0xD5, 0x4D, 0x89, 0xC5, 0xE8, 5, 0, 0, 0, 0x41, 0x5D, 0x5D, 0x5E, 0xC3];
    code.extend(COUNT_STUB);
    let at = place_code(tests_near as *const () as usize, &code).expect("a page");
    // SAFETY: as above; the lists below have the shapes the stub reads.
    let count: extern "system" fn(*const u8, usize, usize) -> f32 = unsafe { std::mem::transmute(at) };
    let models = [[0u32, 0, 7, 0], [0, 0, 0x8000_0001, 0]];
    let batches = models.each_ref().map(|model| [model.as_ptr() as u64]);
    let list = batches.each_ref().map(|batch| batch.as_ptr() as u64);
    let mut bucket = [0u64; 8];
    bucket[5] = list.as_ptr() as u64;
    let base = bucket.as_ptr().cast::<u8>();
    assert_eq!(count(base, 0, 24), 7.0);
    assert_eq!(count(base, 1, 24), 2_147_483_648.0, "without a sign");
}

#[test]
fn the_rows_move_the_records_and_their_read_together() {
    const BASE: usize = 0x1_4000_0000;
    let table = SiteTable::parse(include_str!("../../sites/descriptors.toml")).unwrap();
    let all = || -> Vec<_> {
        let ours = table.sites.iter().filter(|entry| entry.seam == regions::SEAM || entry.seam == SEAM_NODES);
        ours.map(|entry| arena_rows::decode(entry, BASE).unwrap()).collect()
    };
    let at = |form: Form| -> Vec<usize> { all().iter().filter(|row| row.form == form && row.patches()).map(|row| row.rva).collect() };
    assert_eq!(at(Form::BatchPool), [0x25d_878b, 0x35a_4186, 0x35a_4711, 0x4e3_1dcd]);
    assert_eq!(BATCH_POOL_SITES, 4);
    assert_eq!((at(Form::BatchRecords), at(Form::BatchInstances)), (vec![0x35a_3cde], vec![0x25d_8857]));
    assert_eq!((POOL_1.len(), POOL_5[2]), (POOL_5.len(), 5));
    assert_eq!(COUNT_READ.len(), 9);
    for form in [Form::BatchPool, Form::BatchRecords, Form::BatchInstances] {
        let mut rows = all();
        let first = rows.iter().position(|row| row.form == form).unwrap();
        rows.remove(first);
        assert!(arena_rows::facts(&rows).is_err());
    }
}
