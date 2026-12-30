//! The texture catalog's scan: walks every `.ttpf` store as the prewarm does
//! ([`super::walk`]), looks every unit's key up in the `assets` store
//! (`store.manifest` and `store.data`, opened by
//! [`AssetStore::open_inspect`]: read-only, no lock, no writer, nothing
//! created) and fills the rows of [`super::catalog`]. A
//! sample of the held units is decompressed and recompressed to estimate what
//! another disk codec setting would save; identical stored payloads are found
//! from the manifest alone (raw length, stored length, checksum).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use enginehook_cache::{AssetStore, Codec as _, Entry, GDeflate, Key, Level, Place};
use enginehook_contract::refusal::Refusal;

use super::walk::{self, Walked};
use super::catalog::{Probe, Row, dimension_name};

/// The store could not be opened or a sampled payload could not be read.
pub const INDEX: Refusal = Refusal::new("catalog-index");
/// The GDeflate codec could not be loaded or failed on a sampled entry.
pub const CODEC: Refusal = Refusal::new("catalog-codec");

/// What the scan does.
pub struct Options {
    pub threads: usize,
    /// Percent of held units sampled for the codec estimate (0: none).
    pub percent: u32,
    /// Where `dstorage.dll` lives (the GDeflate codec).
    pub dll_dir: PathBuf,
}

/// The scan's result.
pub struct Output {
    pub rows: Vec<Row>,
    /// Store paths relative to the title folder, by row `store` number.
    pub stores: Vec<String>,
    pub probe: Probe,
}

/// A held unit: key, manifest entry and the host format of its texture.
#[derive(Clone, Copy)]
struct Held {
    key: Key,
    entry: Place,
    format: u32,
}

/// Whether `key` is in the `percent` sample (deterministic on the key).
pub fn sampled(key: Key, percent: u32) -> bool {
    let mut b = [0u8; 17];
    b[..4].copy_from_slice(&key.file().to_le_bytes());
    b[4..8].copy_from_slice(&key.size().to_le_bytes());
    b[8..16].copy_from_slice(&key.offset().to_le_bytes());
    b[16] = key.codec();
    xxhash_rust::xxh3::xxh3_64(&b) % 100 < u64::from(percent)
}

/// Identical stored payloads in `entries` (pure): groups, surplus entries and
/// the bytes one shared copy would save. Entries at one pack place count once.
pub fn duplicates(entries: impl Iterator<Item = Entry>) -> (u64, u64, u64) {
    let mut places = HashSet::new();
    let mut groups: HashMap<(u32, u32, u64), u64> = HashMap::new();
    for e in entries {
        if places.insert((e.pack, e.offset)) {
            *groups.entry((e.raw_len, e.stored_len, e.checksum)).or_default() += 1;
        }
    }
    let (mut g, mut extra, mut saved) = (0, 0, 0);
    for ((_, stored, _), n) in groups {
        if n > 1 {
            g += 1;
            extra += n - 1;
            saved += (n - 1) * u64::from(stored);
        }
    }
    (g, extra, saved)
}

/// One page's row and held units, from its walked records.
fn page_row(w: &Walked, store: u16, page: usize, index: &AssetStore) -> Result<Option<(Row, Vec<Held>)>, Refusal> {
    let (listed, _) = w.records(page)?;
    let Some(first) = listed.first() else { return Ok(None) };
    let facts = first.facts;
    let mut seen: HashMap<Key, u64> = HashMap::new();
    for l in &listed {
        for u in &l.units {
            seen.entry(u.key).or_insert(u.id.size);
        }
    }
    let mut row = Row {
        store,
        page: page as u32,
        kind: first.desc[6],
        dimension: dimension_name(facts.dimension),
        format: facts.format,
        width: facts.width,
        height: facts.height,
        depth: facts.depth_or_array,
        mips: facts.mips,
        msaa: first.desc[9],
        units: seen.len() as u32,
        stored_units: 0,
        raw: 0,
        stored: 0,
        console: seen.values().sum(),
    };
    let mut held = Vec::new();
    for key in seen.keys() {
        if let Some(entry) = index.get(*key) {
            row.stored_units += 1;
            row.raw += u64::from(entry.raw_len);
            row.stored += u64::from(entry.stored_len);
            held.push(Held { key: *key, entry, format: facts.format });
        }
    }
    Ok(Some((row, held)))
}

/// Runs `n` jobs on `threads` threads, each thread taking the next index.
fn parallel(n: usize, threads: usize, job: &(dyn Fn(usize) + Sync)) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..threads.max(1) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    job(i);
                }
            });
        }
    });
}

/// Walks `title_dir`'s stores against the `assets` cache folder `assets`
/// (holding `store.manifest` and `store.data`). `progress(done, total)` counts pages.
pub fn scan(title_dir: &Path, assets: &Path, opts: &Options, progress: &(dyn Fn(usize, usize) + Sync)) -> Result<Output, Refusal> {
    let index = AssetStore::open_inspect(assets).map_err(|_| INDEX)?;
    let mut walked = Vec::new();
    let mut names = Vec::new();
    for path in walk::stores(title_dir) {
        if let Ok(w) = Walked::open(title_dir, &path) {
            names.push(path.strip_prefix(title_dir).map_or_else(|_| path.display().to_string(), |p| p.display().to_string()));
            walked.push(w);
        }
    }
    let jobs: Vec<(u16, usize)> = walked.iter().enumerate().flat_map(|(s, w)| (0..w.store.pages.len()).map(move |p| (s as u16, p))).collect();
    let results: Mutex<Vec<(Row, Vec<Held>)>> = Mutex::new(Vec::new());
    let done = AtomicUsize::new(0);
    let step = (jobs.len() / 50).max(1);
    parallel(jobs.len(), opts.threads, &|i| {
        let (s, p) = jobs[i];
        if let Ok(Some(r)) = page_row(&walked[usize::from(s)], s, p, &index) {
            results.lock().unwrap_or_else(|e| e.into_inner()).push(r);
        }
        let n = done.fetch_add(1, Ordering::Relaxed) + 1;
        if n % step == 0 || n == jobs.len() {
            progress(n, jobs.len());
        }
    });
    let mut pairs = results.into_inner().unwrap_or_else(|e| e.into_inner());
    pairs.sort_by_key(|(r, _)| (r.store, r.page));
    let mut rows = Vec::with_capacity(pairs.len());
    let mut held: Vec<Held> = Vec::new();
    for (r, h) in pairs {
        rows.push(r);
        held.extend(h);
    }
    let mut probe = Probe { percent: opts.percent, ..Probe::default() };
    let mut named: HashSet<Key> = HashSet::with_capacity(held.len());
    let mut named_stored = 0u64;
    for h in &held {
        if named.insert(h.key) {
            named_stored += u64::from(h.entry.stored_len);
        }
    }
    let all: Vec<Entry> = index.entries().map_err(|_| INDEX)?.map(|(_, e)| e).collect();
    probe.index_units = all.len() as u64;
    probe.index_stored = all.iter().map(|e| u64::from(e.stored_len)).sum();
    probe.orphan_units = probe.index_units.saturating_sub(named.len() as u64);
    probe.orphan_stored = probe.index_stored.saturating_sub(named_stored);
    (probe.dup_groups, probe.dup_extra_units, probe.dup_saved_bytes) = duplicates(all.iter().copied());
    if opts.percent > 0 {
        let mut picked: Vec<Held> = Vec::new();
        let mut once = HashSet::new();
        for h in &held {
            if sampled(h.key, opts.percent) && once.insert(h.key) {
                picked.push(*h);
            }
        }
        picked.sort_by_key(|h| h.entry.offset);
        sample(&picked, &index, opts, &mut probe)?;
    }
    Ok(Output { rows, stores: names, probe })
}

/// Decompresses each picked unit, recompresses it at the best-ratio level and
/// compresses its stored bytes a second time.
fn sample(picked: &[Held], store: &AssetStore, opts: &Options, probe: &mut Probe) -> Result<(), Refusal> {
    let acc: Mutex<(Probe, Option<Refusal>)> = Mutex::new((Probe::default(), None));
    let threads = opts.threads.max(1);
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let run = || -> Result<Probe, Refusal> {
                    let best = GDeflate::load(&opts.dll_dir, 1, Level::BestRatio).map_err(|_| CODEC)?;
                    let plain = GDeflate::load(&opts.dll_dir, 1, Level::Default).map_err(|_| CODEC)?;
                    let mut local = Probe::default();
                    let (mut stored, mut raw, mut a, mut b) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(h) = picked.get(i) else { break };
                        let e = &h.entry;
                        store.read_stored(h.key, &mut stored).map_err(|_| INDEX)?;
                        raw.clear();
                        plain.decompress_cpu(&stored, e.raw_len as usize, &mut raw).map_err(|_| CODEC)?;
                        a.clear();
                        best.compress(&raw, &mut a).map_err(|_| CODEC)?;
                        b.clear();
                        plain.compress(&stored, &mut b).map_err(|_| CODEC)?;
                        let v = [u64::from(e.raw_len), u64::from(e.stored_len), a.len() as u64, b.len() as u64];
                        local.sampled_units += 1;
                        local.sample_raw += v[0];
                        local.sample_stored += v[1];
                        local.sample_best += v[2].min(v[1]);
                        local.sample_twice += v[3].min(v[1]);
                        let f = local.by_format.entry(h.format).or_insert([0; 4]);
                        for (slot, x) in f.iter_mut().zip([v[0], v[1], v[2].min(v[1]), v[3].min(v[1])]) {
                            *slot += x;
                        }
                    }
                    Ok(local)
                };
                match run() {
                    Ok(local) => {
                        let mut g = acc.lock().unwrap_or_else(|e| e.into_inner());
                        let t = &mut g.0;
                        t.sampled_units += local.sampled_units;
                        t.sample_raw += local.sample_raw;
                        t.sample_stored += local.sample_stored;
                        t.sample_best += local.sample_best;
                        t.sample_twice += local.sample_twice;
                        for (k, v) in local.by_format {
                            let f = t.by_format.entry(k).or_insert([0; 4]);
                            for (slot, x) in f.iter_mut().zip(v) {
                                *slot += x;
                            }
                        }
                    }
                    Err(r) => acc.lock().unwrap_or_else(|e| e.into_inner()).1 = Some(r),
                }
            });
        }
    });
    let (t, failed) = acc.into_inner().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = failed {
        return Err(r);
    }
    probe.sampled_units = t.sampled_units;
    probe.sample_raw = t.sample_raw;
    probe.sample_stored = t.sample_stored;
    probe.sample_best = t.sample_best;
    probe.sample_twice = t.sample_twice;
    probe.by_format = t.by_format;
    Ok(())
}

#[cfg(test)]
#[path = "tests_catalog_scan.rs"]
mod tests;
