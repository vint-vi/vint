//! Frame generation submits directly to the graphics queue. The host's
//! last title submission can retire before these lists finish reading.

pub(super) type Hold = Box<dyn std::any::Any + Send>;

pub(super) fn drained(completed: u64, sent: u64, expired: bool) -> Result<bool, &'static str> {
    if completed == u64::MAX {
        Err("device removed")
    } else if completed >= sent {
        Ok(true)
    } else if expired {
        Err("timed out")
    } else {
        Ok(false)
    }
}

pub(super) fn keep_frame<'a, T: Clone + Send + 'static>(
    prepared: impl Send + 'static,
    scene: &T,
    mut planes: impl Iterator<Item = &'a T>,
) -> Hold {
    // D3D12 lists do not take references to their copy sources or SRVs.
    // Keep the usual single UI plane inline with the scene and copies.
    let ui = planes.next().cloned();
    let extra = planes.cloned().collect::<Vec<_>>();
    Box::new((prepared, scene.clone(), ui, extra))
}

#[derive(Default)]
pub(super) struct Retirements(Vec<(u64, Hold)>);

impl Retirements {
    pub(super) fn keep(&mut self, value: u64, resources: Hold) {
        self.0.push((value, resources));
    }

    /// GetCompletedValue returns UINT64_MAX for a removed device. Never
    /// consume the holds or let the caller reset an allocator on that value.
    #[must_use]
    pub(super) fn complete(&mut self, finished: u64) -> bool {
        if finished == u64::MAX {
            return false;
        }
        self.0.retain(|(value, _)| *value > finished);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn resetting_or_replacing_a_chain_requires_positive_fence_completion() {
        assert_eq!(drained(2, 3, false), Ok(false));
        assert_eq!(drained(3, 3, true), Ok(true));
        assert!(drained(2, 3, true).is_err());
        assert!(drained(u64::MAX, 3, false).is_err());
    }

    #[test]
    fn title_release_keeps_scene_and_all_planes_until_generation_fence() {
        let mut pending = Retirements::default();
        let refs = {
            let scene = Arc::new(1);
            let planes = [Arc::new(2), Arc::new(3)];
            let prepared = Arc::new(4);
            let refs = [&scene, &planes[0], &planes[1], &prepared].map(Arc::downgrade);
            pending.keep(43, keep_frame(prepared, &scene, planes.iter()));
            refs
        };
        // Preparation and composition completed. The proxy fence is still outstanding.
        assert!(pending.complete(42));
        for (index, resource) in refs.iter().enumerate() {
            assert!(
                resource.upgrade().is_some(),
                "released resource {index} early"
            );
        }
        assert!(pending.complete(43));
        assert!(refs.iter().all(|r| r.upgrade().is_none()));
    }

    #[test]
    fn device_removal_is_never_a_completed_generation_fence() {
        let mut pending = Retirements::default();
        let resource = Arc::new(1);
        let removed = Arc::downgrade(&resource);
        pending.keep(1, Box::new(resource));
        assert!(!pending.complete(u64::MAX));
        assert!(removed.upgrade().is_some());
    }
}
