//! Non-diagnostic VBuffer variants. The build and runtime both verify
//! their inputs. Keep the original root and its u252 binding in the host.
use super::{Container, File, FourCC};

struct CounterShader {
    id: &'static str,
    original: &'static str,
    code: &'static [u8],
    #[cfg(test)]
    control: &'static [u8],
}

#[cfg(windows)]
static PROGRAMS: &[CounterShader] = include!(concat!(env!("OUT_DIR"), "/quiet_rays.rs"));
#[cfg(not(windows))]
static PROGRAMS: &[CounterShader] = &[];

// Compare the entire validation record after removing exactly the one
// raw UAV at u252, space1. Preserve wave and group sizes and every flag.
fn without_counts(psv: &[u8]) -> Option<Vec<u8>> {
    let word = |at: usize| Some(u32::from_le_bytes(psv.get(at..at + 4)?.try_into().ok()?));
    let count_at = 4 + word(0)? as usize;
    let n = word(count_at)?;
    let stride = word(count_at + 4)? as usize;
    if stride < 16 || n < 2 {
        return None;
    }
    let base = count_at + 8;
    let records = psv.get(base..base.checked_add((n as usize).checked_mul(stride)?)?)?;
    let at = records
        .chunks_exact(stride)
        .position(|r| r[..16] == [7u32, 1, 252, 252].map(u32::to_le_bytes).as_flattened()[..])?;
    let mut out = psv.to_vec();
    out[count_at..count_at + 4].copy_from_slice(&(n - 1).to_le_bytes());
    out.drain(base + at * stride..base + (at + 1) * stride);
    Some(out)
}

fn compatible(old: &[u8], new: &[u8]) -> bool {
    let (Ok(a), Ok(b)) = (Container::parse(old), Container::parse(new)) else {
        return false;
    };
    let Some(psv) = a.part(FourCC::PSV0).and_then(|p| without_counts(p.data)) else {
        return false;
    };
    b.part(FourCC::PSV0).is_some_and(|p| p.data == psv)
        && b.part(FourCC::RTS0).is_none()
        && [FourCC::SFI0, FourCC::ISG1, FourCC::OSG1]
            .into_iter()
            .all(|tag| matches!((a.part(tag),b.part(tag)),(Some(x),Some(y)) if x.data==y.data))
}

pub(super) fn select(hash: &str, stage: &str, file: &File) -> Option<&'static [u8]> {
    if cfg!(feature = "diagnostics")
        || stage != "compute"
        || file.heap
        || file.digest_set
        || file.interface.is_some()
    {
        return None;
    }
    let kernel = PROGRAMS.iter().find(|p| p.id == hash)?;
    if std::env::var("VINT_HUSTLER_COUNTERS").as_deref() != Ok("1")
        || blake3::hash(&file.bytes).to_hex().as_str() != kernel.original
        || !compatible(&file.bytes, kernel.code)
    {
        return None;
    }
    tracing::info!(hash, "Hustler-AMD ray diagnostics suppressed");
    Some(kernel.code)
}

#[cfg(all(windows, test))]
#[test]
fn hustler_only_the_position_counter_binding_disappears() {
    assert_eq!(PROGRAMS.len(), 6);
    for p in PROGRAMS {
        assert_eq!(blake3::hash(p.control).to_hex().as_str(), p.original);
        assert!(compatible(p.control, p.code), "{}", p.id);
        assert!(!compatible(p.code, p.control));
        assert!(!compatible(p.control, p.control));
        assert!(!compatible(&[], p.code));
    }
}
