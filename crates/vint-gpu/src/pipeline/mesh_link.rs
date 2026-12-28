//! Repair oversized mesh outputs and optionally trim ordinary pairs.
//! A quad variant has its own pixel code.
//! The stage objects and their binding plans keep their original lifetime.

use super::{KEPT, Shader};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, atomic::Ordering::Relaxed};
use vint_shader::emit::mesh_link::{Linked, link, oversized};

type Key = (blake3::Hash, blake3::Hash, bool);
type Cell = Arc<OnceLock<Option<Arc<Linked>>>>;
static LINKS: LazyLock<Mutex<HashMap<Key, Cell>>> = LazyLock::new(Default::default);
// Only selected ordinary links can pack. The pipeline cache keys the
// resulting bytecodes and the standalone shader cache never sees them.
static PACK: LazyLock<bool> =
    LazyLock::new(|| std::env::var("VINT_MESH_PACK").is_ok_and(|v| v.trim() == "1"));
static TRIM: LazyLock<Trim> = LazyLock::new(|| {
    Trim::parse(&std::env::var("VINT_MESH_TRIM").unwrap_or_default()).unwrap_or_else(|| {
        tracing::warn!("invalid VINT_MESH_TRIM selection, retaining ordinary mesh outputs");
        Trim::Off
    })
});

// Limit cold driver builds to observed producer/consumer pairs. The IDs
// only select a trial. They never establish compatibility or cache identity.
enum Trim {
    Off,
    All,
    Pairs(HashSet<(u64, u64)>),
}

impl Trim {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "" | "0" => return Some(Self::Off),
            "1" => return Some(Self::All),
            _ => {}
        }
        let mut pairs = HashSet::new();
        for item in value.split(',') {
            let (m, p) = item.split_once(':')?;
            if !pairs.insert(Self::pair(m, p)?) {
                return None;
            }
        }
        Some(Self::Pairs(pairs))
    }

    fn pair(m: &str, p: &str) -> Option<(u64, u64)> {
        let id = |s: &str| {
            if s.len() != 16 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            u64::from_str_radix(s, 16).ok()
        };
        Some((id(m)?, id(p)?))
    }

    fn selected(&self, m: &str, p: &str) -> bool {
        match self {
            Self::Off => false,
            Self::All => true,
            Self::Pairs(pairs) => Self::pair(m, p).is_some_and(|id| pairs.contains(&id)),
        }
    }
}

pub(super) fn get(mesh: &Shader, pixel: &Shader, quad: bool) -> Option<Arc<Linked>> {
    let ms = mesh.translated()?;
    let trim = TRIM.selected(&mesh.hash, &pixel.hash);
    if ms.replaced || (!trim && !oversized(&ms.host.dxil)) {
        return None;
    }
    let ps = if quad {
        pixel.quad_translated()?
    } else {
        pixel.translated()?
    };
    if ps.replaced {
        return None;
    }
    // A pair is shared by many raster states. Use both complete translated
    // bytecodes. Never hold the shared map lock during either compilation.
    let key = (
        blake3::hash(&ms.host.dxil),
        blake3::hash(&ps.host.dxil),
        quad,
    );
    let cell = LINKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(key)
        .or_default()
        .clone();
    cell.get_or_init(|| {
        let Some(pair) = link(
            &ms.host,
            &mesh.container,
            &ps.host,
            &pixel.container,
            quad,
            trim,
            *PACK,
        ) else {
            if oversized(&ms.host.dxil) {
                tracing::warn!(
                    ?mesh,
                    ?pixel,
                    quad,
                    "could not reduce the mesh output within the DX12 budget"
                );
            }
            return None;
        };
        tracing::debug!(
            ?mesh,
            ?pixel,
            quad,
            before = pair.bytes_before,
            after = pair.bytes_after,
            "linked mesh output within the DX12 budget"
        );
        KEPT[2].fetch_add(2, Relaxed);
        KEPT[3].fetch_add((pair.mesh.len() + pair.pixel.len()) as u64, Relaxed);
        Some(Arc::new(pair))
    })
    .clone()
}

#[cfg(test)]
#[test]
fn trim_only_for_explicit_pair_and_reject_malformed_lists() {
    let (m, p) = ("0123456789abcdef", "0011223344556677");
    let pair = format!("{m}:{p}");
    let trial = Trim::parse(&pair).unwrap();
    assert!(trial.selected(m, p));
    assert!(!trial.selected(p, m));
    assert!(!trial.selected(m, m));
    assert!(!Trim::parse("").unwrap().selected(m, p));
    assert!(Trim::parse("1").unwrap().selected(m, p));
    assert!(Trim::parse(&format!("{pair},{pair}")).is_none());
    assert!(Trim::parse(&format!("{pair},{m}:1")).is_none());
    assert!(Trim::parse(&format!("{pair},")).is_none());
}

/// Run in its own process. Reads the private creation list and validates
/// copies of linked bytecode without starting the title, device or writers.
#[cfg(all(test, windows))]
#[test]
#[ignore = "VINT_LIST_BENCH_DIR, Windows SDK and an isolated test process"]
fn validate_recorded_mesh_links() {
    use super::{blobs, created};
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;
    use vint_shader::emit::{self, validator::Validator};

    let dir = PathBuf::from(std::env::var_os("VINT_LIST_BENCH_DIR").expect("private list"));
    blobs::use_pipeline_cache(dir.clone());
    assert_eq!(blobs::dir(), Some(&dir));
    created::audit::indoor_host();

    let mut pairs = BTreeMap::<String, BTreeSet<String>>::new();
    for record in created::list() {
        let find = |stage| record.shaders.iter().find(|(s, _)| *s == stage);
        if let (Some((_, ms)), Some((_, ps))) = (find("mesh"), find("pixel")) {
            pairs.entry(ms.clone()).or_default().insert(ps.clone());
        }
    }
    let bytes = created::container_bytes();
    let mut stored = created::ListedShaders::new(&bytes);
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    let mut count = 0;
    let mut meshes = 0;
    let mut unique = BTreeSet::new();
    for (m, consumers) in pairs {
        let mesh = stored.resolve("mesh", &m).unwrap();
        let ms = emit::translate(&mesh.container).unwrap_or_else(|e| panic!("mesh {m}: {e:?}"));
        let repair = oversized(&ms.dxil);
        if !repair && !consumers.iter().any(|p| TRIM.selected(&m, p)) {
            continue;
        }
        meshes += 1;
        for p in consumers {
            let trim = TRIM.selected(&m, &p);
            if !repair && !trim {
                continue;
            }
            let pixel = stored.resolve("pixel", &p).unwrap();
            for quad in [false, true] {
                let ps = if quad {
                    emit::translate_quad_masked(&pixel.container)
                } else {
                    emit::translate(&pixel.container)
                }
                .unwrap_or_else(|e| panic!("pixel {p}: {e:?}"));
                let Some(pair) = link(
                    &ms,
                    &mesh.container,
                    &ps,
                    &pixel.container,
                    quad,
                    trim,
                    *PACK,
                ) else {
                    assert!(!repair, "no link {m} {p} quad={quad}");
                    continue;
                };
                assert!(pair.bytes_after < pair.bytes_before && !oversized(&pair.mesh));
                for mut stage in [pair.mesh, pair.pixel] {
                    unique.insert(*blake3::hash(&stage).as_bytes());
                    validator
                        .validate(&mut stage)
                        .unwrap_or_else(|e| panic!("{m} {p} quad={quad}: {e}"));
                    count += 1;
                }
            }
        }
    }
    assert!(count > 0, "no linked pairs in this catalog");
    eprintln!(
        "meshes={meshes} links={} checked={count} unique={}",
        count / 2,
        unique.len()
    );
}
