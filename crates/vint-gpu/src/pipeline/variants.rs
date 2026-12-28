//! Picture variants belong to the original title pipeline. Keep both host
//! objects alive so command lists recorded before an F10 change remain valid.
//! The title's pipeline key and preload list still identify one logical PSO.

use std::sync::{Arc, OnceLock};

use super::host::{GraphicsState, HostPipeline};
use super::{Shader, translate};
use crate::picture::{self, Effect};
use crate::{heat_haze, nodof, shader_replace, temporal_aa};

pub(super) struct Variants {
    primary: HostPipeline,
    alternate: Option<Box<Alternates<HostPipeline>>>,
}

/// Some temporal resolves compute the focus radius as well. A shared
/// program needs independent variants and a third one with both changes.
/// Only a program that matches both effects allocates the second pair.
pub(super) struct Alternates<T> {
    effect: Effect,
    first: T,
    other: Option<Box<Additional<T>>>,
}

struct Additional<T> {
    effect: Effect,
    second: T,
    both: T,
}

impl<T> Alternates<T> {
    fn single(effect: Effect, first: T) -> Self {
        Self {
            effect,
            first,
            other: None,
        }
    }

    fn with(mut self, effect: Effect, second: T, both: T) -> Self {
        self.other = Some(Box::new(Additional {
            effect,
            second,
            both,
        }));
        self
    }

    fn select<'a>(&'a self, primary: &'a T, mut changed: impl FnMut(Effect) -> bool) -> &'a T {
        let first = changed(self.effect);
        if let Some(o) = &self.other
            && changed(o.effect)
        {
            return if first { &o.both } else { &o.second };
        }
        if first { &self.first } else { primary }
    }

    /// A refused secondary PSO must not take down a working primary override.
    /// Without a combined variant we keep the first effect only, so one
    /// setting can never silently undo another.
    fn build<U>(
        &self,
        mut make: impl FnMut(&T) -> Option<U>,
        mut refuse: impl FnMut(Effect),
    ) -> Option<Alternates<U>> {
        let first = make(&self.first).or_else(|| {
            refuse(self.effect);
            None
        });
        let Some(o) = &self.other else {
            return first.map(|t| Alternates::single(self.effect, t));
        };
        let Some(second) = make(&o.second) else {
            refuse(o.effect);
            return first.map(|t| Alternates::single(self.effect, t));
        };
        let Some(first) = first else {
            return Some(Alternates::single(o.effect, second));
        };
        let single = Alternates::single(self.effect, first);
        if let Some(both) = make(&o.both) {
            Some(single.with(o.effect, second, both))
        } else {
            refuse(o.effect);
            Some(single)
        }
    }
}

impl Variants {
    /// Called on the worker only after the primary has been accepted for
    /// retention. An on-disk-only warmup never forces either state resident.
    pub(super) fn new(
        primary: HostPipeline,
        shaders: &[Arc<Shader>],
        graphics: Option<&GraphicsState>,
        quad: bool,
    ) -> Self {
        let alternate = shaders.iter().enumerate().find_map(|(i, shader)| {
            let variants = shader.picture_variant()?;
            // Only pixel or compute stages can match. There is one per PSO.
            let mut stages = shaders.to_vec();
            variants
                .build(
                    |variant| {
                        stages[i] = variant.clone();
                        HostPipeline::new(&stages, graphics, quad)
                    },
                    |effect| {
                        picture::failed(effect, &shader.hash, "host refused alternate pipeline")
                    },
                )
                .map(Box::new)
        });
        Self { primary, alternate }
    }

    #[inline]
    pub(super) fn selected(&self) -> &HostPipeline {
        match self.alternate.as_deref() {
            Some(variants) => variants.select(&self.primary, picture::alternate),
            None => &self.primary,
        }
    }
}

impl Shader {
    fn picture_variant(&self) -> Option<&Alternates<Arc<Self>>> {
        if !matches!(self.stage, "pixel" | "compute") {
            return None;
        }
        self.alternate
            .get_or_init(|| {
                use Effect::{DepthOfField, HeatHaze, TemporalAa, Vignette};
                let variant = |effect| match self.make_variant(effect) {
                    Ok(variant) => variant.map(Arc::new),
                    Err(why) => {
                        picture::failed(effect, &self.hash, why);
                        None
                    }
                };
                if self.stage == "pixel" && self.hash == shader_replace::COMPOSITE {
                    return Some(Alternates::single(Vignette, variant(Vignette)?));
                }
                if self.stage == "pixel" && heat_haze::matches(&self.hash) {
                    return Some(Alternates::single(HeatHaze, variant(HeatHaze)?));
                }
                let dof = nodof::matches(&self.hash)
                    .then(|| variant(DepthOfField))
                    .flatten();
                let temporal = (self.stage == "compute" && temporal_aa::matches(&self.hash))
                    .then(|| variant(TemporalAa))
                    .flatten();
                match (dof, temporal) {
                    (Some(dof), Some(temporal)) => {
                        // The temporal edit validates the entire original digest.
                        // Only then apply the independent DoF edit to its copy.
                        let first = Alternates::single(DepthOfField, dof);
                        match temporal.make_variant(DepthOfField) {
                            Ok(Some(both)) => {
                                Some(first.with(TemporalAa, temporal, Arc::new(both)))
                            }
                            _ => {
                                picture::failed(
                                    TemporalAa,
                                    &self.hash,
                                    "cannot combine scene history and DoF",
                                );
                                Some(first)
                            }
                        }
                    }
                    (Some(dof), None) => Some(Alternates::single(DepthOfField, dof)),
                    (None, Some(temporal)) => Some(Alternates::single(TemporalAa, temporal)),
                    (None, None) => None,
                }
            })
            .as_ref()
    }

    fn make_variant(&self, effect: Effect) -> Result<Option<Self>, &'static str> {
        let original = self.translated().ok_or("primary translation unavailable")?;
        if original.replaced && effect != Effect::Vignette {
            return Err("custom shader replacement installed");
        }
        let container = match effect {
            Effect::DepthOfField => nodof::disabled_container(&self.container, &self.hash)?,
            Effect::TemporalAa => temporal_aa::disabled_container(&self.container, &self.hash)?,
            Effect::HeatHaze => heat_haze::disabled_container(&self.container, &self.hash)?,
            Effect::Vignette => {
                if !original.replaced {
                    return Err("base composite replacement unavailable");
                }
                Some(self.container.clone())
            }
        };
        let Some(container) = container else {
            return Ok(None);
        };
        let mut translated =
            translate(&container, false).map_err(|_| "variant translation failed")?;
        if effect == Effect::Vignette {
            shader_replace::apply_vignette(&self.hash, self.stage, &mut translated.host)
                .ok_or("vignette replacement unavailable")?;
            translated.replaced = true;
        }
        if translated.threads != original.threads
            || translated.stores != original.stores
            || translated.stores_by_address != original.stores_by_address
            || translated.stores_images != original.stores_images
        {
            return Err("picture variant changed dispatch or write semantics");
        }
        if translated.host.dxil == original.host.dxil {
            return Err("picture variant did not change the translated program");
        }
        Ok(Some(Self {
            stage: self.stage,
            hash: self.hash.clone(),
            container,
            foliage: OnceLock::new(),
            translated: OnceLock::from(Some(translated)),
            quad: OnceLock::new(),
            alternate: OnceLock::new(),
        }))
    }
}

#[test]
fn joint_variants_preserve_both_choices_and_independent_fallbacks() {
    let (a, b) = (Effect::DepthOfField, Effect::TemporalAa);
    let programs = Alternates::single(a, 1).with(b, 2, 3);
    let mut rejected = vec![];
    for fail in [0, 1, 2, 3] {
        let states = programs
            .build(|&i| (i != fail).then_some(i), |e| rejected.push(e))
            .unwrap();
        let expected = match fail {
            0 => [0, 1, 2, 3],
            1 => [0, 0, 2, 2],
            _ => [0, 1, 0, 1],
        };
        for (mask, want) in expected.into_iter().enumerate() {
            assert_eq!(
                *states.select(&0, |e| mask & if e == a { 1 } else { 2 } != 0),
                want
            );
        }
    }
    assert_eq!(rejected, [a, b, b]);
}

/// Local regression with a copied shader catalog. No title execution,
/// writing back to the catalog, or exporting containers into the repository.
#[test]
#[ignore = "needs VINT_PICTURE_TEST_SHADERS, VINT_SHADER_REPLACE and a private test process"]
fn verify_picture_variants_on_private_catalog() {
    use crate::pipeline::created::ListedShaders;
    use vint_shader::emit;

    let source = std::env::var_os("VINT_PICTURE_TEST_SHADERS").expect("copied created-shaders.bin");
    let bytes = std::fs::read(source).unwrap();
    let mut index = ListedShaders::new(&bytes);
    emit::set_host_amd(true);
    emit::set_host_rdna(true);
    emit::set_host_rdna2(false);
    emit::set_host_max_wave(64);
    emit::set_host_native_16bit(true);
    emit::set_view_heap_limit(999_999);
    emit::set_view_title_limit(606_782);
    shader_replace::open().unwrap();
    let mut visited = 0;
    let mut changed = 0;
    let mut composite = false;
    let mut scene = 0;
    let mut heat = 0;
    let mut combined = 0;
    let keys: std::collections::BTreeSet<_> = nodof::PROGRAMS
        .into_iter()
        .chain(temporal_aa::PROGRAMS)
        .chain(heat_haze::PROGRAMS)
        .chain([shader_replace::COMPOSITE])
        .collect();
    for key in keys {
        let stage = match key {
            "1dca253e4b0cc674"
            | "456f02b52910aabc"
            | "4786c6423491f17d"
            | "f987c56098b9faff"
            | "fc1d3a0b71275bae"
            | shader_replace::COMPOSITE => "pixel",
            key if heat_haze::matches(key) => "pixel",
            _ => "compute",
        };
        let Some(shader) = index.resolve(stage, key) else {
            continue;
        };
        visited += 1;
        let primary = shader.translated().expect("primary translation failed");
        let variants = shader.picture_variant();
        assert_eq!(&blake3::hash(&shader.container).to_hex()[..16], key);
        let Some(variants) = variants else {
            assert!(nodof::matches(key) && !temporal_aa::matches(key));
            assert!(
                nodof::disabled_container(&shader.container, key)
                    .unwrap()
                    .is_none()
            );
            continue;
        };
        assert!(Arc::ptr_eq(&shader, variants.select(&shader, |_| false)));
        let variant = variants.select(&shader, |e| e == variants.effect);
        let alternative = variant.translated().unwrap();
        assert_ne!(primary.host.dxil, alternative.host.dxil);
        assert_eq!(primary.threads, alternative.threads);
        assert_eq!(primary.stores_images, alternative.stores_images);
        if variants.effect == Effect::Vignette {
            assert!(primary.replaced && alternative.replaced);
            assert_eq!(primary.host.user_data, alternative.host.user_data);
            assert_eq!(primary.host.samplers, alternative.host.samplers);
            composite = true;
        } else {
            assert_ne!(shader.container, variant.container);
            match variants.effect {
                Effect::DepthOfField => {
                    assert_eq!(primary.host.user_data, alternative.host.user_data, "{key}");
                    assert_eq!(primary.host.samplers, alternative.host.samplers, "{key}");
                    changed += 1;
                }
                Effect::TemporalAa => scene += 1,
                Effect::HeatHaze => heat += 1,
                Effect::Vignette => unreachable!(),
            }
        }
        if temporal_aa::matches(key) && nodof::matches(key) {
            let temporal = variants
                .select(&shader, |e| e == Effect::TemporalAa)
                .translated()
                .unwrap();
            let both = variants.select(&shader, |_| true).translated().unwrap();
            let mut digests = std::collections::HashSet::new();
            for t in [primary, alternative, temporal, both] {
                assert!(digests.insert(blake3::hash(&t.host.dxil)));
                assert_eq!(t.threads, primary.threads);
                assert_eq!(t.stores_images, primary.stores_images);
            }
            scene += 1;
            combined += 1;
        }
    }
    println!(
        "Picture programs inspected {visited}, DoF {changed}, scene history {scene}, paired {combined}, heat {heat}, composite {composite}"
    );
    assert_eq!(changed, 12, "expected all focus producers and composites");
    assert!(composite && scene > 0 && heat > 0 && combined > 0);
}
