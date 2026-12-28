//! Pick the instruction that tells us what kind of descriptor a scalar
//! load reads. Some large pixel programs reload a descriptor hundreds
//! of times. Walking all uses for every possible twin was cubic.

use super::{Address, HashMap, HashSet, Resources, Role, Site, Source, Value};

type Load = (usize, u32, Option<Value>, &'static str);
type Use = (Site, u8);

fn key(a: Address, name: &'static str) -> Load {
    (a.param, a.offset, a.dynamic, name)
}

#[derive(Default)]
pub(super) struct DescriptorUses {
    direct: HashMap<Site, Use>,
    twins: HashMap<Load, Use>,
    pub(super) samplers: HashSet<Site>,
}

impl DescriptorUses {
    pub(super) fn new(res: &Resources, opcode: impl Fn(Site) -> (&'static str, bool)) -> Self {
        let mut uses = Self::default();
        // Prefer a buffer or image instruction to a scalar buffer load.
        // Within each class keep descriptor order and the first matching
        // leaf, including repeated leaves of a select or phi.
        for scalar in [false, true] {
            for desc in &res.descriptors {
                if opcode(desc.site).1 != scalar {
                    continue;
                }
                for source in desc.source.leaves() {
                    if let Source::Loaded { load, first } = *source {
                        match desc.role {
                            Role::Resource => {
                                uses.direct.entry(load).or_insert((desc.site, first));
                            }
                            Role::Sampler => {
                                uses.samplers.insert(load);
                            }
                        }
                    }
                }
            }
        }
        // The first twin in scalar site order wins, even if its own best
        // use is a scalar load. Only real uses can supply a twin.
        for &(site, address) in &res.scalar {
            if let Some(&u) = uses.direct.get(&site) {
                uses.twins.entry(key(address, opcode(site).0)).or_insert(u);
            }
        }
        uses
    }

    pub(super) fn lookup(&self, site: Site, a: Option<Address>, name: &'static str) -> Option<Use> {
        self.direct
            .get(&site)
            .copied()
            .or_else(|| self.twins.get(&key(a?, name)).copied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::Descriptor;

    #[test]
    fn direct_and_twin_use_have_different_precedence() {
        let mut res = Resources::default();
        let address = Address {
            param: 1,
            offset: 32,
            dynamic: Some(Value(7)),
        };
        res.scalar = vec![((0, 0), address), ((0, 1), address)];
        let loaded = |i, first| Source::Loaded {
            load: (0, i),
            first,
        };
        let add = |site, role, source| Descriptor { site, role, source };
        res.descriptors = vec![
            add((1, 0), Role::Resource, loaded(1, 0)),
            add((1, 1), Role::Resource, loaded(0, 4)),
            add((2, 0), Role::Sampler, loaded(2, 0)),
            add(
                (2, 1),
                Role::Resource,
                Source::Phi {
                    block: 2,
                    args: vec![loaded(1, 4), loaded(1, 0)],
                },
            ),
            add((2, 2), Role::Resource, loaded(1, 1)),
        ];
        let load = "s_load_dwordx8";
        let index = DescriptorUses::new(&res, |(b, _)| (load, b == 1));
        let a = Some(address);
        assert_eq!(index.lookup((0, 1), a, load), Some(((2, 1), 4)));
        assert_eq!(index.lookup((0, 2), a, load), Some(((1, 1), 4)));
        assert!(index.samplers.contains(&(0, 2)));
        assert_eq!(index.lookup((0, 2), a, "s_load_dwordx4"), None);
        for other in [
            Address {
                param: 2,
                ..address
            },
            Address {
                offset: 36,
                ..address
            },
            Address {
                dynamic: None,
                ..address
            },
        ] {
            assert_eq!(index.lookup((0, 2), Some(other), load), None);
        }
    }
}
