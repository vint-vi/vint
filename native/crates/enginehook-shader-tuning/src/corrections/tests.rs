use super::{CORRECTIONS, fog_tiles, full_reflections, lamp_filter, lamp_shadows, mesh_record, reflection_tile, start_values, tile_edges, tiles_outside, untraced_rays, water_columns};
use crate::build::{Build, bytes, whole};
use crate::rows::run_corrections;
use crate::run::{Memory, Texture, run};
use enginehook_decompiler::{clean::*, improve::improve};

/// The program as a row gets it.
fn improved(b: Build) -> Clean {
    let mut p = b.finish();
    improve(&mut p).unwrap();
    p
}

fn buffer(b: &mut Build, class: Class) -> Binding {
    whole(b.resource(class, Shape::Bytes, Bound::Root { slot: class as u8 }))
}

/// Stores `(count, last, 0, 0)`, `times` times.
fn record(last: u32, times: u32) -> Clean {
    let mut b = Build::new([1; 3]);
    let to = buffer(&mut b, Class::Write);
    let count = b.input(Input::GroupId(0), Ty::U32);
    let [zero, last] = [0, last].map(|n| b.u32(n));
    for n in 0..times {
        let data = b.make(Op::Vector, Ty::of(Scalar::U32, 4), &[count, last, zero, zero]);
        b.store(to, bytes(None, 16 * n), data);
    }
    improved(b)
}

#[test]
fn a_mesh_record_gets_ones() {
    let mut p = record(0, 1);
    assert!(mesh_record::repair(&mut p));
    check::check(&p).unwrap();
    let stores = p.bodies[0].iter().filter_map(|s| match *s {
        Stmt::Do(v) => match p.def(v).op {
            Op::Access(a) => match p.access(a).what {
                What::Store { data, .. } => Some(p.def(data).args),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    });
    let stores: Vec<_> = stores.collect();
    let [args] = stores[..] else { panic!("{stores:?}") };
    assert_eq!(p.def(args[0]).op, Op::Input(Input::GroupId(0)));
    assert_eq!([1, 2, 3].map(|n| p.constant(args[n])), [Some(1), Some(1), Some(0)]);
}

/// The name of the first correction of a program.
fn first(digest: &[u8; 16]) -> &'static str {
    CORRECTIONS.iter().find(|row| row.programs.contains(digest)).unwrap().name
}

#[test]
fn another_program_is_refused_by_name_or_left_alone() {
    for mut p in [record(7, 1), record(0, 2), record(0, 0)] {
        let before = p.clone();
        for digest in CORRECTIONS.iter().flat_map(|row| row.programs) {
            let stopped = run_corrections(digest, &mut p).unwrap_err();
            assert_eq!(stopped.name, "shader-repair");
            assert!(stopped.why.starts_with(first(digest)), "{stopped}");
        }
        assert_eq!(run_corrections(&[0; 16], &mut p), Ok(vec![]));
        assert_eq!(p, before);
    }
}

/// Each lane is one of 3 by 3 tiles and takes a place in the list; the grid is
/// 2 wide and 3 high.
#[test]
fn a_tile_outside_the_grid_takes_no_place() {
    let mut b = Build::new([3, 3, 1]);
    let grid = buffer(&mut b, Class::Constants);
    let list = buffer(&mut b, Class::Write);
    let [x, y] = [0, 1].map(|n| b.input(Input::ThreadInGroup(n), Ty::U32));
    let [one, four, sixteen] = [1, 4, 16].map(|n| b.u32(n));
    let place = b.atomic(list, bytes(None, 0), Atomic::Add, one, None);
    let size = b.load(grid, bytes(None, 0), Ty::of(Scalar::U32, 2));
    let [w, h] = [0, 1].map(|n| b.make(Op::Part(n), Ty::U32, &[size]));
    // The console's compiler orders the factors as it likes.
    let start = b.make(Op::IntMul, Ty::U32, &[h, w]);
    let place = b.make(Op::IntAdd, Ty::U32, &[place, start]);
    let byte = b.make(Op::IntMul, Ty::U32, &[place, four]);
    let column = b.make(Op::ShiftLeft, Ty::U32, &[x, sixteen]);
    let tile = b.make(Op::Or, Ty::U32, &[column, y]);
    b.store(list, bytes(byte, 4), tile);
    let mut p = improved(b);
    assert!(fog_tiles::repair(&mut p));
    check::check(&p).unwrap();
    let mut memory = Memory { buffers: vec![vec![2, 3], vec![0; 16]], ..Default::default() };
    run(&p, [1; 3], &mut memory).unwrap();
    let list = &memory.buffers[1];
    assert_eq!(list[0], 6, "the places taken");
    let mut tiles = list[7..].to_vec();
    tiles.sort_unstable();
    assert_eq!(tiles, [0, 0, 0, 0, 1, 2, 1 << 16, 1 << 16 | 1, 1 << 16 | 2]);
}

/// Loads the ray of a texel and, behind the question `ask`, its colour, and
/// stores one part of the colour or 7; `known`: it looks at the bit as well.
fn ray(ask: Compare, known: bool) -> Clean {
    let mut b = Build::new([1; 3]);
    let to = buffer(&mut b, Class::Write);
    let [rays, colours] = [(Element::Unsigned, 1), (Element::Float, 3)].map(|(element, channels)| {
        let r = b.resource(Class::Read, Shape::Texture2D { array: false, samples: false }, Bound::Root { slot: 8 + channels });
        (b.p.resources[r.0 as usize].element, b.p.resources[r.0 as usize].channels) = (element, channels);
        whole(r)
    });
    let x = b.input(Input::GroupId(0), Ty::U32);
    let y = b.u32(0);
    let at = Address::Texel([Some(x), Some(y), None, None]);
    let id = b.load(rays, at, Ty::U32);
    let (none, bit, seven) = (b.u32(u32::MAX), b.u32(1 << 29), b.f32(7.0));
    let j = b.join(seven);
    if known {
        let v = b.make(Op::And, Ty::U32, &[id, bit]);
        b.store(to, bytes(None, 4), v);
    }
    let when = b.make(Op::Compare(ask), Ty::BOOL, &[id, none]);
    let read = |b: &mut Build| {
        let colour = b.load(colours, at, Ty::of(Scalar::F32, 3));
        let green = b.make(Op::Part(1), Ty::F32, &[colour]);
        b.line(Stmt::Set(j, green));
    };
    if ask == Compare::IntNe { b.choose(when, read, |_| {}) } else { b.choose(when, |_| {}, read) }
    let v = b.read(j);
    b.store(to, bytes(None, 0), v);
    improved(b)
}

/// Whether the lanes with these bits in their ray reach the colour.
fn reads_colour(p: &Clean, id: u32) -> bool {
    let (when, yes) = p.bodies[p.main.0 as usize]
        .iter()
        .find_map(|s| match *s {
            Stmt::If { when, then, .. } => Some((when, !p.bodies[then.0 as usize].is_empty())),
            _ => None,
        })
        .unwrap();
    fn value(p: &Clean, v: Value, id: u32) -> u32 {
        let d = p.def(v);
        let arg = |n: usize| value(p, d.args[n], id);
        match d.op {
            Op::Constant(k) => k,
            Op::Access(_) => id,
            Op::And => arg(0) & arg(1),
            Op::BoolAnd => arg(0) & arg(1),
            Op::BoolOr => arg(0) | arg(1),
            Op::Compare(Compare::IntEq) => u32::from(arg(0) == arg(1)),
            Op::Compare(Compare::IntNe) => u32::from(arg(0) != arg(1)),
            op => panic!("{op:?}"),
        }
    }
    (value(p, when, id) != 0) == yes
}

#[test]
fn a_ray_that_was_not_traced_is_none() {
    for ask in [Compare::IntNe, Compare::IntEq] {
        let title = ray(ask, false);
        let mut p = title.clone();
        assert!(untraced_rays::repair(&mut p));
        check::check(&p).unwrap();
        for (id, before, now) in [(5, true, true), (5 | 1 << 29, true, false), (u32::MAX, false, false), (1 << 30, true, true)] {
            assert_eq!([reads_colour(&title, id), reads_colour(&p, id)], [before, now], "{id:#x}");
        }
        // Where the program asks itself there is nothing to repair.
        assert!(!untraced_rays::repair(&mut ray(ask, true)));
    }
}

/// Each of 8 lanes writes the half `2 + lane` and reads the one in front of it
/// and the one 8 back; `tile`: the byte of the first.
fn tile(tile: u32) -> Clean {
    let mut b = Build::new([8, 1, 1]);
    let to = buffer(&mut b, Class::Write);
    let lane = b.input(Input::ThreadInGroup(0), Ty::U32);
    let [one, two, four] = [1, 2, 4].map(|n| b.u32(n));
    let byte = b.make(Op::ShiftLeft, Ty::U32, &[lane, one]);
    let mine = b.make(Op::IntAdd, Ty::U32, &[lane, two]);
    let short = Ty::one(Scalar::U16);
    let mine = b.make(Op::Half(0), short, &[mine]);
    let none = b.constant(Scalar::U16, 0);
    b.store(None, bytes(byte, tile), mine);
    b.effect(Op::GroupBarrier { meets: true });
    for (n, back) in [2, 16].into_iter().enumerate() {
        let v = b.load(None, bytes(byte, 32 - back), short);
        let v = b.make(Op::PackHalves, Ty::U32, &[v, none]);
        let at = b.make(Op::IntMul, Ty::U32, &[lane, four]);
        b.store(to, bytes(at, 32 * n as u32), v);
    }
    b.p.group_bytes = 64;
    improved(b)
}

#[test]
fn a_neighbour_in_front_of_the_tile_is_far() {
    let stored = |p: &Clean| {
        let mut memory = Memory { buffers: vec![vec![0; 16]], ..Default::default() };
        run(p, [1; 3], &mut memory).unwrap();
        memory.buffers.remove(0)
    };
    let mut p = tile(32);
    assert!(tile_edges::repair(&mut p));
    check::check(&p).unwrap();
    let mut want = vec![0x7C00, 2, 3, 4, 5, 6, 7, 8];
    want.extend([0x7C00; 8]);
    assert_eq!(stored(&p), want);
    assert!(!tile_edges::repair(&mut tile(30)));
}

/// A tile of 8 by 8: the threads with a depth put the smallest and the largest
/// of their depths together, from start values that the thread at `start`
/// writes, and each stores both; the others store nothing.
fn water(start: u32) -> Clean {
    let mut b = Build::new([8, 8, 1]);
    let depths = buffer(&mut b, Class::Read);
    let to = buffer(&mut b, Class::Write);
    let [x, y] = [0, 1].map(|n| b.input(Input::ThreadInGroup(n), Ty::U32));
    let [start, none, all, three, four] = [start, 0, u32::MAX, 3, 4].map(|n| b.u32(n));
    let row = b.make(Op::ShiftLeft, Ty::U32, &[y, three]);
    let thread = b.make(Op::IntAdd, Ty::U32, &[row, x]);
    let byte = b.make(Op::IntMul, Ty::U32, &[thread, four]);
    let depth = b.load(depths, bytes(byte, 0), Ty::U32);
    let wet = b.make(Op::Compare(Compare::IntNe), Ty::BOOL, &[depth, none]);
    let yes = |b: &mut Build| {
        let both = b.make(Op::Or, Ty::U32, &[y, x]);
        let first = b.make(Op::Compare(Compare::IntEq), Ty::BOOL, &[start, both]);
        let write = |b: &mut Build| {
            b.store(None, bytes(None, 0), none);
            b.store(None, bytes(None, 4), all);
        };
        b.choose(first, write, |_| {});
        b.effect(Op::GroupBarrier { meets: true });
        b.atomic(None, bytes(None, 0), Atomic::UnsignedMax, depth, None);
        b.atomic(None, bytes(None, 4), Atomic::UnsignedMin, depth, None);
        b.effect(Op::GroupBarrier { meets: true });
        let [most, least] = [0, 4].map(|at| b.load(None, bytes(None, at), Ty::U32));
        b.store(to, bytes(byte, 0), least);
        b.store(to, bytes(byte, 256), most);
    };
    b.choose(wet, yes, |_| {});
    b.p.group_bytes = 8;
    improved(b)
}

/// The words of group memory are 0 in front of a group here; on a card they are
/// what the last group left.
#[test]
fn a_tile_whose_first_pixel_is_dry_starts_from_the_start_values() {
    let depths = |dry: fn(usize) -> bool| (0..64).map(|n| if dry(n) { 0 } else { 100 + n as u32 }).collect::<Vec<_>>();
    let stored = |p: &Clean, depths: &[u32]| {
        let mut memory = Memory { buffers: vec![depths.to_vec(), vec![7; 128]], ..Default::default() };
        run(p, [1; 3], &mut memory).unwrap();
        memory.buffers.remove(1)
    };
    let want = |depths: &[u32]| {
        let wet = || depths.iter().copied().filter(|&d| d != 0);
        let of = |v: u32| depths.iter().map(move |&d| if d == 0 { 7 } else { v });
        of(wet().min().unwrap_or(0)).chain(of(wet().max().unwrap_or(0))).collect::<Vec<_>>()
    };
    let title = water(0);
    let mut p = title.clone();
    assert!(start_values::repair(&mut p));
    check::check(&p).unwrap();
    // Thread 0 is there: the same as before.
    for d in [depths(|_| false), depths(|n| n % 3 == 1), depths(|n| n > 0)] {
        assert_eq!([stored(&title, &d), stored(&p, &d)], [want(&d), want(&d)]);
    }
    // It is not: the smallest depth was that of no pixel of the tile.
    for d in [depths(|n| n == 0), depths(|n| n < 37), depths(|n| n != 63)] {
        assert_ne!(stored(&title, &d), want(&d));
        assert_eq!(stored(&p, &d), want(&d));
    }
    let dry = depths(|_| true);
    assert_eq!(stored(&p, &dry), [7; 128]);
}

#[test]
fn start_values_of_another_form_are_refused() {
    // Another thread writes them, or the group is more than one wave.
    assert!(!start_values::repair(&mut water(1)));
    let mut p = water(0);
    p.wave = 32;
    assert!(!start_values::repair(&mut p));
}

/// Each group of 8 by 8 pixels fills group memory with the texels under it and
/// two more on each side, as the title does it: a texel's place and its three
/// colours. Then each pixel adds up the 25 around its own and stores the sum;
/// `ratio`: the picture's size over the reflections', in the first word.
fn resolve() -> Clean {
    let mut b = Build::new([8, 8, 1]);
    let constants = buffer(&mut b, Class::Constants);
    let to = buffer(&mut b, Class::Write);
    let u = Ty::U32;
    let [gx, gy] = [0, 1].map(|n| b.input(Input::GroupId(n), u));
    let [x, y] = [0, 1].map(|n| b.input(Input::ThreadInGroup(n), u));
    let k: Vec<_> = (0..=8).map(|n| b.u32(n)).collect();
    let [corner, last, border, all, width] = [!7, !63, 2u32.wrapping_neg(), 64, 97].map(|n| b.u32(n));
    let ratio = b.load(constants, bytes(None, 0), u);
    b.p.values[ratio.0 as usize].uniform = true;
    let row = b.make(Op::ShiftLeft, u, &[y, k[3]]);
    let thread = b.make(Op::IntAdd, u, &[row, x]);
    let mut pixel = [k[0]; 2];
    let mut start = [k[0]; 2];
    for (n, (g, t)) in [(gx, x), (gy, y)].into_iter().enumerate() {
        let first = b.make(Op::ShiftLeft, u, &[g, k[3]]);
        pixel[n] = b.make(Op::IntAdd, u, &[first, t]);
        let tile = b.make(Op::And, u, &[corner, pixel[n]]);
        let texel = b.make(Op::UnsignedDiv, u, &[tile, ratio]);
        start[n] = b.make(Op::IntAdd, u, &[border, texel]);
    }
    let next = b.join(thread);
    b.turns(|b, turn| {
        let i = b.read(next);
        let column = b.make(Op::And, u, &[i, k[7]]);
        let row = b.make(Op::ShiftRight, u, &[i, k[3]]);
        let [cx, cy] = [(start[0], column), (start[1], row)].map(|(s, n)| b.make(Op::IntAdd, u, &[s, n]));
        let down = b.make(Op::IntMul, u, &[cy, width]);
        let texel = b.make(Op::IntAdd, u, &[down, cx]);
        let columns = b.make(Op::ShiftLeft, u, &[column, k[3]]);
        let n = b.make(Op::IntAdd, u, &[columns, row]);
        let [four, eight] = [2, 3].map(|s| b.make(Op::ShiftLeft, u, &[n, k[s]]));
        let twelve = b.make(Op::IntAdd, u, &[eight, four]);
        for (c, more) in (1..4).enumerate() {
            let colour = b.make(Op::IntMul, u, &[texel, k[more]]);
            b.store(None, bytes(twelve, 260 + 4 * c as u32), colour);
        }
        b.store(None, bytes(four, 4), texel);
        let after = b.make(Op::IntAdd, u, &[all, i]);
        b.line(Stmt::Set(next, after));
        let done = b.make(Op::Compare(Compare::UnsignedLt), Ty::BOOL, &[i, last]);
        b.choose(done, |b| b.line(Stmt::Break(turn)), |_| {});
    });
    b.effect(Op::GroupBarrier { meets: true });
    let own = [0, 1].map(|n| {
        let texel = b.make(Op::UnsignedDiv, u, &[pixel[n], ratio]);
        b.make(Op::IntSub, u, &[texel, start[n]])
    });
    let mut sum = k[0];
    for dx in 0..5u32 {
        let away = b.u32(dx.wrapping_sub(2));
        let column = b.make(Op::IntAdd, u, &[own[0], away]);
        let column = b.make(Op::ShiftLeft, u, &[column, k[3]]);
        for dy in 0..5u32 {
            let away = b.u32(dy.wrapping_sub(2));
            let n = b.make(Op::IntAdd, u, &[column, own[1]]);
            let n = b.make(Op::IntAdd, u, &[away, n]);
            let [four, eight] = [2, 3].map(|s| b.make(Op::ShiftLeft, u, &[n, k[s]]));
            let twelve = b.make(Op::IntAdd, u, &[eight, four]);
            let read = [bytes(four, 4), bytes(twelve, 260), bytes(twelve, 264), bytes(twelve, 268)];
            for at in read {
                let v = b.load(None, at, u);
                sum = b.make(Op::IntAdd, u, &[sum, v]);
            }
        }
    }
    // 64 words a group, of three by two.
    let three = b.make(Op::IntMul, u, &[gy, k[3]]);
    let group = b.make(Op::IntAdd, u, &[three, gx]);
    let first = b.make(Op::IntMul, u, &[group, all]);
    let word = b.make(Op::IntAdd, u, &[first, thread]);
    let byte = b.make(Op::ShiftLeft, u, &[word, k[2]]);
    b.store(to, bytes(byte, 0), sum);
    b.p.group_bytes = 1536;
    improved(b)
}

#[test]
fn a_group_holds_its_texels_at_both_sizes_of_the_reflections() {
    let stored = |p: &Clean, ratio: u32| {
        let mut memory = Memory { buffers: vec![vec![ratio], vec![0; 6 * 64]], group_is_held: p.group_bytes > 1536, ..Default::default() };
        run(p, [3, 2, 1], &mut memory).unwrap();
        memory.buffers.remove(1)
    };
    let want = |ratio: u32| {
        let pixel = |n: u32| {
            let (group, thread) = (n / 64, n % 64);
            let [x, y] = [group % 3 * 8 + thread % 8, group / 3 * 8 + thread / 8].map(|c| c / ratio);
            // 25 texels, each its place and that times 1, 2 and 3.
            (25 * 7u32).wrapping_mul(y.wrapping_mul(97).wrapping_add(x))
        };
        (0..6 * 64).map(pixel).collect::<Vec<_>>()
    };
    let title = resolve();
    let mut p = title.clone();
    assert!(reflection_tile::repair(&mut p));
    check::check(&p).unwrap();
    assert_eq!(p.group_bytes, 2308);
    assert_eq!([stored(&title, 2), stored(&p, 2)], [want(2), want(2)]);
    assert_ne!(stored(&title, 1), want(1));
    assert_eq!(stored(&p, 1), want(1));
    // Once is enough, and a program without the form stays.
    assert!(!reflection_tile::repair(&mut p));
    assert!(!reflection_tile::repair(&mut water(0)));
}

/// Each texel of the reflections writes its number, from 1 on, to the pixels
/// under it, 32 a row, and beside each the word it kept for that pixel's texel.
/// The first two words are the widths of the reflections and of the picture.
/// `far`: a fourth pixel that is not one more than the first.
fn spread(far: bool) -> Clean {
    let mut b = Build::new([8, 8, 1]);
    let constants = buffer(&mut b, Class::Constants);
    let to = b.resource(Class::Write, Shape::Texture2D { array: false, samples: false }, Bound::Root { slot: 9 });
    let kept = b.resource(Class::Write, Shape::Texture2D { array: false, samples: false }, Bound::Root { slot: 10 });
    for r in [to, kept] {
        (b.p.resources[r.0 as usize].element, b.p.resources[r.0 as usize].channels) = (Element::Unsigned, 1);
    }
    let u = Ty::U32;
    let [width, picture] = [0, 4].map(|at| {
        let v = b.load(constants, bytes(None, at), Ty::F32);
        b.p.values[v.0 as usize].uniform = true;
        v
    });
    let half = b.make(Op::Compare(Compare::FloatLt), Ty::BOOL, &[width, picture]);
    b.p.values[half.0 as usize].uniform = true;
    let [zero, one, two, five] = [0, 1, 2, 5].map(|n| b.u32(n));
    let groups = b.make(Op::Select, u, &[half, one, two]);
    let [x, y] = [0, 1].map(|n| b.input(Input::DispatchThread(n), u));
    let row = b.make(Op::ShiftLeft, u, &[y, five]);
    let number = b.make(Op::IntAdd, u, &[row, x]);
    let number = b.make(Op::IntAdd, u, &[number, one]);
    let [px, py] = [x, y].map(|n| b.make(Op::ShiftLeft, u, &[n, one]));
    let write = |b: &mut Build, x, y, data| b.store(whole(to), Address::Texel([Some(x), Some(y), None, None]), data);
    // Not lost, for the form has it.
    let grouped = b.make(Op::ShiftLeft, u, &[groups, five]);
    b.store(whole(kept), Address::Texel([Some(zero), Some(zero), None, None]), grouped);
    write(&mut b, px, py, number);
    let right = b.make(Op::Or, u, &[px, one]);
    let down = b.make(Op::IntAdd, u, &[one, py]);
    write(&mut b, right, py, number);
    write(&mut b, px, down, number);
    let right = if far { b.make(Op::IntAdd, u, &[px, two]) } else { right };
    write(&mut b, right, down, number);
    let texel = [px, py].map(|n| {
        let half = b.f32(0.5);
        let n = b.make(Op::SignedToFloat, Ty::F32, &[n]);
        let n = b.make(Op::FloatMulZero, Ty::F32, &[half, n]);
        b.make(Op::FloatToUnsigned, u, &[n])
    });
    let next = b.make(Op::IntAdd, u, &[texel[0], one]);
    b.store(whole(kept), Address::Texel([Some(next), Some(texel[1]), None, None]), number);
    improved(b)
}

#[test]
fn a_texel_as_large_as_a_pixel_writes_that_pixel_alone() {
    let stored = |p: &Clean, groups: u32, width: f32| {
        let empty = |w: u32, h: u32| Texture { size: [w, h, 1], channels: 1, whole: true, levels: vec![vec![0; (w * h) as usize]] };
        let words = vec![width.to_bits(), 32f32.to_bits()];
        let textures = vec![(1, empty(32, 32)), (2, empty(33, 32))];
        let mut memory = Memory { buffers: vec![words, vec![], vec![]], textures, ..Default::default() };
        run(p, [groups, groups, 1], &mut memory).unwrap();
        [1, 0].map(|n| memory.textures.remove(n).1.levels.remove(0))
    };
    let want = |ratio: u32| {
        let mut kept = vec![0; 33 * 32];
        for n in 0..(32 / ratio) * (32 / ratio) {
            let (x, y) = (n % (32 / ratio), n / (32 / ratio));
            kept[(y * 33 + x + 1) as usize] = y * 32 + x + 1;
        }
        kept[0] = if ratio == 2 { 32 } else { 64 };
        [kept, (0..32 * 32).map(|n| n / 32 / ratio * 32 + n % 32 / ratio + 1).collect::<Vec<_>>()]
    };
    let title = spread(false);
    let mut p = title.clone();
    assert!(full_reflections::repair(&mut p));
    check::check(&p).unwrap();
    assert_eq!([stored(&title, 2, 16.0), stored(&p, 2, 16.0)], [want(2), want(2)]);
    assert_ne!(stored(&title, 4, 32.0)[1], want(1)[1]);
    assert_eq!(stored(&p, 4, 32.0), want(1));
    assert!(!full_reflections::repair(&mut p));
    assert!(!full_reflections::repair(&mut spread(true)));
    assert!(!full_reflections::repair(&mut water(0)));
}

/// A group of 8 by 8 pixels stores its number, from 1 on, in one column of a
/// volume: the one under its pixel of the number in the third word. In front of
/// it are the size of a pixel and the columns down, behind it those across.
fn columns() -> Clean {
    let mut b = Build::new([8, 8, 1]);
    let constants = buffer(&mut b, Class::Constants);
    let to = b.resource(Class::Write, Shape::Texture3D, Bound::Root { slot: 9 });
    (b.p.resources[to.0 as usize].element, b.p.resources[to.0 as usize].channels) = (Element::Unsigned, 1);
    let [height, down, chosen, width, across] = [Ty::F32, Ty::F32, Ty::U32, Ty::F32, Ty::F32].map(|ty| {
        let at = b.p.accesses.len() as u32 * 4;
        let v = b.load(constants, bytes(None, at), ty);
        b.p.values[v.0 as usize].uniform = true;
        v
    });
    let (half, one) = (b.f32(0.5), b.u32(1));
    let [x, y] = [0, 1].map(|n| {
        let id = b.input(Input::DispatchThread(n), Ty::U32);
        let id = b.make(Op::UnsignedToFloat, Ty::F32, &[id]);
        let middle = b.make(Op::FloatAdd, Ty::F32, &[half, id]);
        let (pixel, count) = [(width, across), (height, down)][usize::from(n)];
        let place = b.make(Op::FloatMul, Ty::F32, &[pixel, middle]);
        let at = b.make(Op::FloatMulZero, Ty::F32, &[count, place]);
        b.make(Op::FloatToUnsigned, Ty::U32, &[at])
    });
    let thread = b.input(Input::GroupIndex, Ty::U32);
    let group = b.input(Input::GroupId(1), Ty::U32);
    let number = b.make(Op::IntAdd, Ty::U32, &[group, one]);
    let zero = b.u32(0);
    let when = b.make(Op::Compare(Compare::IntEq), Ty::BOOL, &[thread, chosen]);
    b.choose(when, |b| b.store(whole(to), Address::Texel([Some(x), Some(y), Some(zero), None]), number), |_| {});
    improved(b)
}

#[test]
fn every_group_writes_its_own_column_of_light() {
    // `rows` of pixels, and the thread that each group chooses.
    let stored = |p: &Clean, rows: u32, chosen: u32| {
        let groups = rows.div_ceil(8);
        let volume = Texture { size: [1, groups, 1], channels: 1, whole: true, levels: vec![vec![0; groups as usize]] };
        let words = vec![(1.0 / rows as f32).to_bits(), (groups as f32).to_bits(), chosen, 0.125f32.to_bits(), 1.0f32.to_bits()];
        let mut memory = Memory { buffers: vec![words, vec![]], textures: vec![(1, volume)], ..Default::default() };
        run(p, [1, groups, 1], &mut memory).unwrap();
        memory.textures.remove(0).1.levels.remove(0)
    };
    let title = columns();
    let mut p = title.clone();
    assert!(water_columns::repair(&mut p));
    check::check(&p).unwrap();
    let all = |rows: u32| (1..=rows.div_ceil(8)).collect::<Vec<_>>();
    // The sizes divide: the same as before, whichever thread is chosen.
    for chosen in [0, 27, 63] {
        assert_eq!([stored(&title, 720, chosen), stored(&p, 720, chosen)], [all(720), all(720)]);
    }
    // 1080, 1107 and 1706 pixels of the picture, by two.
    for rows in [540, 554, 853] {
        assert!(stored(&title, rows, 63).contains(&0));
        for chosen in [0, 27, 63] {
            assert_eq!(stored(&p, rows, chosen), all(rows), "{rows} rows, thread {chosen}");
        }
    }
    assert!(!water_columns::repair(&mut water(0)));
}

/// A group of 64 tiles counts those that want a shadow: thread 0 clears the
/// count and stores the sum in the group's word. The first words are how many
/// tiles there are, how many a row has and how many of them are in the picture;
/// behind them is a word for each tile.
fn sort() -> Clean {
    let mut b = Build::new([64, 1, 1]);
    let tiles = buffer(&mut b, Class::Read);
    let to = buffer(&mut b, Class::Write);
    let (u, is) = (Ty::U32, Op::Compare(Compare::IntEq));
    let [id, thread, group] = [Input::DispatchThread(0), Input::ThreadInGroup(0), Input::GroupId(0)].map(|n| b.input(n, u));
    let [zero, one, two, all] = [0, 1, 2, u32::MAX].map(|n| b.u32(n));
    let [count, row, seen] = [0, 4, 8].map(|at| b.load(tiles, bytes(None, at), u));
    let column = b.make(Op::UnsignedRem, u, &[id, row]);
    let shown = b.make(Op::Compare(Compare::UnsignedLt), Ty::BOOL, &[column, seen]);
    let [word, there] = [0; 2].map(|_| b.join(zero));
    let picked = |b: &mut Build| {
        let listed = b.make(Op::Compare(Compare::UnsignedLt), Ty::BOOL, &[id, count]);
        let read = |b: &mut Build| {
            let byte = b.make(Op::ShiftLeft, Ty::U32, &[id, two]);
            let tile = b.load(tiles, bytes(byte, 12), Ty::U32);
            b.line(Stmt::Set(word, tile));
            b.line(Stmt::Set(there, all));
        };
        b.choose(listed, read, |_| {});
    };
    b.choose(shown, picked, |_| {});
    let [word, there] = [word, there].map(|j| b.read(j));
    let when = b.make(is, Ty::BOOL, &[all, there]);
    let count = |b: &mut Build| {
        let bit = b.make(Op::And, u, &[one, word]);
        let wants = b.make(is, Ty::BOOL, &[one, bit]);
        let first = b.make(is, Ty::BOOL, &[zero, thread]);
        b.choose(first, |b| b.store(None, bytes(None, 0), zero), |_| {});
        b.effect(Op::GroupBarrier { meets: true });
        let more = b.make(Op::Select, u, &[wants, one, zero]);
        b.atomic(None, bytes(None, 0), Atomic::Add, more, None);
        b.effect(Op::GroupBarrier { meets: true });
        let sum = |b: &mut Build| {
            let sum = b.load(None, bytes(None, 0), Ty::U32);
            let byte = b.make(Op::ShiftLeft, Ty::U32, &[group, two]);
            b.store(to, bytes(byte, 0), sum);
        };
        b.choose(first, sum, |_| {});
    };
    b.choose(when, count, |_| {});
    b.p.group_bytes = 4;
    improved(b)
}

#[test]
fn a_group_whose_first_tile_is_past_the_picture_counts_the_others() {
    // 256 tiles in rows of `row`, of which the first `seen` are in the picture.
    let stored = |p: &Clean, row: u32, seen: u32| {
        let words = [240, row, seen].into_iter().chain((0..256).map(|n| 8 | u32::from(n % 3 != 0))).collect();
        let mut memory = Memory { buffers: vec![words, vec![77; 4]], ..Default::default() };
        run(p, [4, 1, 1], &mut memory).unwrap();
        memory.buffers.remove(1)
    };
    let want = |row: u32, seen: u32| {
        let there = |n: &u32| *n < 240 && n % row < seen && n % 3 != 0;
        (0..4).map(|g| (64 * g..64 * g + 64).filter(there).count() as u32).collect::<Vec<_>>()
    };
    let title = sort();
    let mut p = title.clone();
    assert!(tiles_outside::repair(&mut p));
    check::check(&p).unwrap();
    // Rows as wide as the picture, and wider ones whose rest thread 0 does not meet.
    for (row, seen) in [(16, 16), (30, 30), (32, 20)] {
        assert_eq!([stored(&title, row, seen), stored(&p, row, seen)], [want(row, seen), want(row, seen)]);
    }
    for (row, seen) in [(30, 4), (48, 16), (100, 60)] {
        assert!(stored(&title, row, seen).contains(&77));
        assert_eq!(stored(&p, row, seen), want(row, seen), "{seen} of {row}");
    }
    assert!(!tiles_outside::repair(&mut p));
    assert!(!tiles_outside::repair(&mut water(0)));
}

/// Each thread stores the light of its texel, which it reads as the lighting
/// programs do; the constant is the word of flags.
fn lit() -> Clean {
    let mut b = Build::new([64, 1, 1]);
    let constants = buffer(&mut b, Class::Constants);
    let shadows = b.resource(Class::Read, Shape::Texture2D { array: false, samples: false }, Bound::Root { slot: 8 });
    (b.p.resources[shadows.0 as usize].element, b.p.resources[shadows.0 as usize].channels) = (Element::Unsigned, 1);
    let to = buffer(&mut b, Class::Write);
    let u = Ty::U32;
    let group = b.input(Input::GroupId(0), u);
    let thread = b.input(Input::DispatchThread(0), u);
    let [zero, one, two, four, fifteen] = [0, 1, 2, 4, 15].map(|n| b.u32(n));
    let flags = b.load(constants, bytes(None, 0), u);
    b.p.values[flags.0 as usize].uniform = true;
    let bit = b.make(Op::And, u, &[one, flags]);
    let byte = b.load(whole(shadows), Address::Texel([Some(thread), Some(group), None, None]), u);
    let light = b.f32(1.0);
    let light = b.join(light);
    let when = b.make(Op::Compare(Compare::IntEq), Ty::BOOL, &[bit, zero]);
    let share = |b: &mut Build, n: Value, of: f32| {
        let (n, of) = (b.make(Op::UnsignedToFloat, Ty::F32, &[n]), b.f32(1.0 / of));
        let share = b.make(Op::FloatMulZero, Ty::F32, &[of, n]);
        b.line(Stmt::Set(light, share));
    };
    let halves = |b: &mut Build| {
        let low = b.make(Op::And, Ty::U32, &[fifteen, byte]);
        let high = b.make(Op::ShiftRight, Ty::U32, &[byte, four]);
        let odd = b.make(Op::And, Ty::U32, &[one, thread]);
        let odd = b.make(Op::Compare(Compare::IntEq), Ty::BOOL, &[one, odd]);
        let n = b.make(Op::Select, Ty::U32, &[odd, high, low]);
        share(b, n, 15.0);
    };
    b.choose(when, |b| share(b, byte, 255.0), halves);
    let light = b.read(light);
    let at = b.make(Op::ShiftLeft, u, &[thread, two]);
    b.store(to, bytes(at, 0), light);
    improved(b)
}

#[test]
fn a_packed_texel_of_the_lamps_shadows_is_read_as_one() {
    let read = |p: &Clean, flags: u32, from: u32| {
        let texels = (from..from + 64).collect();
        let shadows = Texture { size: [64, 1, 1], channels: 1, whole: true, levels: vec![texels] };
        let mut memory = Memory { buffers: vec![vec![flags], vec![], vec![0; 64]], textures: vec![(1, shadows)], ..Default::default() };
        run(p, [1; 3], &mut memory).unwrap();
        memory.buffers.remove(2).into_iter().map(f32::from_bits).collect::<Vec<_>>()
    };
    let title = lit();
    let mut p = title.clone();
    assert!(lamp_shadows::repair(&mut p));
    check::check(&p).unwrap();
    // Every byte: the count in the top bits says nothing of the light.
    for from in [0, 64, 128, 192] {
        // Other bits of the word change nothing.
        for flags in [4, 4 | 2 | 8 | 32] {
            for (n, light) in read(&p, flags, from).into_iter().enumerate() {
                assert!((light - (n as f32 / 63.0).powi(2)).abs() < 1e-6, "{light} of {n}");
            }
        }
        // Not packed, or two shares in a byte: as the title reads it.
        for flags in [0, 2 | 8 | 32, 1, 1 | 4] {
            assert_eq!(read(&p, flags, from), read(&title, flags, from), "flags {flags}");
        }
    }
    assert!(!lamp_shadows::repair(&mut water(0)));
}

/// A tile of 8 by 8 pixels stores the packed root of its light: the lane's own,
/// or where the constant says so with that of the 8 lanes 2 pixels away.
fn blur() -> Clean {
    let mut b = Build::new([8, 8, 1]);
    let constants = buffer(&mut b, Class::Constants);
    let from = buffer(&mut b, Class::Read);
    let to = buffer(&mut b, Class::Write);
    let (u, f) = (Ty::U32, Ty::F32);
    let wide = b.load(constants, bytes(None, 0), u);
    let [x, y] = [0, 1].map(|n| b.input(Input::ThreadInGroup(n), u));
    let thread = b.input(Input::GroupIndex, u);
    let [zero, two, three, seven] = [0, 2, 3, 7].map(|n| b.u32(n));
    let at = b.make(Op::ShiftLeft, u, &[thread, two]);
    let own = b.load(from, bytes(at, 0), f);
    let light = b.join(own);
    let when = b.make(Op::Compare(Compare::IntNe), Ty::BOOL, &[wide, zero]);
    let gather = |b: &mut Build| {
        let mut near = |v: Value, by: i32| {
            let by = b.u32(by as u32);
            let v = b.make(Op::IntAdd, u, &[v, by]);
            let v = b.make(Op::SignedMax, u, &[v, zero]);
            b.make(Op::SignedMin, u, &[v, seven])
        };
        let [across, down] = [x, y].map(|v| [near(v, -2), near(v, 0), near(v, 2)]);
        let mut sum = own;
        for (row, column) in (0..9).map(|n| (n / 3, n % 3)).filter(|n| *n != (1, 1)) {
            let row = b.make(Op::ShiftLeft, u, &[down[row], three]);
            let lane = b.make(Op::IntAdd, u, &[row, across[column]]);
            let there = b.make(Op::LaneAt, f, &[own, lane]);
            sum = b.make(Op::FloatAdd, f, &[there, sum]);
        }
        b.line(Stmt::Set(light, sum));
    };
    b.choose(when, gather, |_| {});
    let light = b.read(light);
    let root = b.make(Op::Root, f, &[light]);
    let [most, half] = [63.0, 0.5].map(|n| b.f32(n));
    let six = b.make(Op::Fused, f, &[most, root, half]);
    let six = b.make(Op::FloatToUnsigned, u, &[six]);
    b.store(to, bytes(at, 0), six);
    improved(b)
}

#[test]
fn the_wide_blur_of_the_lamps_shadows_is_a_mean() {
    let stored = |p: &Clean, wide: u32, light: &dyn Fn(u32) -> f32| {
        let texels = (0..64).map(|n| light(n).to_bits()).collect();
        let mut memory = Memory { buffers: vec![vec![wide], texels, vec![0; 64]], ..Default::default() };
        run(p, [1; 3], &mut memory).unwrap();
        memory.buffers.remove(2)
    };
    let title = blur();
    let mut p = title.clone();
    assert!(lamp_filter::repair(&mut p));
    check::check(&p).unwrap();
    // Full light runs into the count without the row.
    assert_eq!(stored(&title, 1, &|_| 1.0), [189; 64]);
    assert_eq!(stored(&p, 1, &|_| 1.0), [63; 64]);
    // The right half lit: 3 of 9 beside the edge, held to the tile at its rim.
    let half = |n: u32| f32::from(u8::from(n % 8 > 3));
    let want = |share: f32| (63.0 * share.sqrt() + 0.5) as u32;
    let row = [0.0, 0.0, 1.0 / 3.0, 1.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0, 1.0, 1.0].map(want);
    assert_eq!(stored(&p, 1, &half), row.repeat(8));
    assert_eq!(stored(&p, 0, &half), stored(&title, 0, &half));
    assert!(!lamp_filter::repair(&mut p));
    assert!(!lamp_filter::repair(&mut water(0)));
}

/// The tool's check has to know which programs are not the title's own any more.
#[test]
fn a_program_with_a_row_is_known_by_name() {
    for digest in CORRECTIONS.iter().flat_map(|row| row.programs) {
        assert_eq!(crate::corrected(&crate::empty::empty_compute(*digest)), Some(first(digest)));
    }
    assert_eq!(crate::corrected(&crate::empty::empty_compute([0; 16])), None);
}
