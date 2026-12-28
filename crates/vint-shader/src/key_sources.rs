//! Keep the installed translator cache warm through the switch rename.
//! Only these complete, reviewed files can use their previous key bytes.
//! An edit (even a comment) keys that file by its own bytes immediately.
//! Remove that row when modifying a file. Never re-pin a changed translator.

use std::borrow::Cow;

#[rustfmt::skip]
const RENAMED: &[(&str, &str)] = &[
    ("emit/bitcode.rs", "86437d51fd71aeda491aa1b083ce6202959336600d46ea48ac18a48e565d2724"),
    ("emit/host.rs", "4c8cac251bfb7f0fb1d7d7cf438c01fb0b85db67d6e35c737d8380bbaba86d17"),
    ("emit/rayquery.rs", "fd66f3aeabab443cd9bac48188dd297f858268e32fc1a3af6ec825b5f489d218"),
    ("emit/sites.rs", "d393170b472940a4f515905913048a8108b3e5bcec86147aa417fa76ca60469f"),
    ("emit/validator.rs", "f9c053f340dc30c60da30cc5e0b2783e0954a1fcdd8f5e9d16514dc6623b0817"),
    ("io.rs", "c09f61fd077036a27e252ae0585b0f7d663ffe333493ff7e10f045d0cc5dc1dc"),
    ("native.rs", "c10c39d21da426fd30596bac475ee0bf3f884de602b793d608c99f0a9777084b"),
    ("resource.rs", "12a2a48faf8c360095e368e25ba72a1ada2e6d415877614f96e5077d4dfa9757"),
    ("spill.rs", "5b76e7176fc348bdf5cb139c4b715bf423c4cfb5a0d9e52ce59dd47c08a355d6"),
    ("structure.rs", "1bfe555db40a2250d3d606134c2c09d30dbf0afa1169180e5d3078666ae5c9bb"),
];

pub(crate) fn keyed<'a>(path: &str, text: &'a str) -> Cow<'a, str> {
    // Placement, light decoding and resolved views run only on companion PSOs. Tiled lighting,
    // shadows, ray marching and mesh reads key their implementations in rules_for. Exclude
    // only these exact additions, retaining every ordinary translator byte.
    let hooks: &[&str] = match path {
        "lib.rs" => &[
            "pub use emit::runtime_v9_counts;\n",
        ],
        "emit/mod.rs" => &[
            "pub use bitcode::opt::v9::runtime_v9_counts;\n",
            "pub use bitcode::opt::deferred::with_deferred_level;\n",
            "pub use bitcode::opt::light_records::with_light_records;\n",
            "pub use bitcode::opt::light_rows::with_light_rows;\n",
            "pub use bitcode::opt::mesh_constants::with_mesh_constants;\n",
            "pub use bitcode::opt::placement::lighting_kernel_placed;\n",
            "#[cfg(feature = \"product-probe\")]\npub use bitcode::opt::products::products_probe;\n",
            "pub use bitcode::opt::resolved::{CHECKER_REACH, with_checker_rows};\n",
            "pub use bitcode::opt::resolved::{\n    CONSTANT_SRV, CONSTANT_VIEWS, ConstantView, RESOLVED_CBV, ResolvedOrigin, ResolvedWord,\n    with_constant_views, with_resolved, with_resolved_cbv, with_resolved_origins,\n};\n",
        ],
        "emit/bitcode/opt.rs" => &[
            "pub(crate) mod v9;\n",
            "pub(crate) mod hustler;\n",
            "        let mut scoped = hustler::Scoped::current();\n",
            concat!(
                "                    let (known, known_undo) =\n",
                "                        scoped.table(self, b, i, class, &mut known, &mut known_undo);\n",
            ),
            "#[path = \"opt/tiled/deferred.rs\"]\npub(crate) mod deferred;\n",
            "#[path = \"opt/tiled/light_records.rs\"]\npub(crate) mod light_records;\n",
            "#[path = \"opt/tiled/light_rows.rs\"]\npub(crate) mod light_rows;\n",
            "#[path = \"opt/tiled/march.rs\"]\npub(crate) mod march;\n",
            "#[path = \"opt/tiled/march_constants.rs\"]\npub(crate) mod march_constants;\n",
            "#[path = \"opt/tiled/march_depth.rs\"]\npub(crate) mod march_depth;\n",
            "#[path = \"opt/tiled/march_rows.rs\"]\npub(crate) mod march_rows;\n",
            "#[path = \"opt/tiled/march_slices.rs\"]\npub(crate) mod march_slices;\n",
            "#[path = \"opt/tiled/mesh_allocation.rs\"]\npub(crate) mod mesh_allocation;\n",
            "#[path = \"opt/tiled/mesh_constants.rs\"]\npub(crate) mod mesh_constants;\n",
            "#[path = \"opt/tiled/mesh_rows.rs\"]\npub(crate) mod mesh_rows;\n",
            "pub(crate) mod placement;\n",
            "pub(crate) mod v8;\n",
            "#[path = \"opt/tiled/lane_demand.rs\"]\npub(crate) mod lane_demand;\n",
            "#[path = \"opt/tiled/products.rs\"]\npub(crate) mod products;\n",
            "#[path = \"opt/tiled/zero_tests.rs\"]\npub(crate) mod zero_tests;\n",
            "#[path = \"opt/tiled/resolved.rs\"]\npub(crate) mod resolved;\n",
            "#[path = \"opt/tiled/rows.rs\"]\nmod rows;\n",
            "#[path = \"opt/tiled/shadow_faces.rs\"]\npub(crate) mod shadow_faces;\n",
            "#[path = \"opt/tiled/shadows.rs\"]\npub(crate) mod shadows;\n",
            "pub(crate) mod tiled;\n",
        ],
        "emit/shader.rs" => &[
            "            self.m.runtime_v9(passes);\n",
            "            self.m.hustler_profile(passes);\n",
            "            self.m.runtime_v8(passes);\n",
            "            self.m.deferred_level(passes);\n",
            "            self.march_depth(passes);\n",
            "            self.march_slices(passes);\n",
            "            self.m.light_rows(self.pixel, passes);\n",
            "            self.m.light_records(self.pixel, passes);\n",
            "            self.m.lane_demand(passes);\n",
            "            self.m.products(passes);\n",
            "            self.m.zero_tests(passes);\n",
            "                self.mesh_constants(passes);\n",
            "            self.resolved_views(passes);\n",
            "                self.m.place_probe_values(passes);\n",
            "                self.m.place_ray_values(passes, opt);\n",
            "            self.m.tiled_lighting(self.pixel, passes);\n",
            "            let early = self.stage_mesh_allocation(passes, early);\n",
            concat!(
                "            if self.threads.is_some() && self.mesh.is_none() {\n",
                "                self.m.march(passes);\n",
                "            }\n",
            ),
            concat!(
                "            if self.threads.is_some() && self.mesh.is_none() {\n",
                "                self.m.march_rows(passes);\n",
                "            }\n",
            ),
            concat!(
                "            if self.mesh.is_some() {\n",
                "                self.m.mesh_rows(passes);\n",
                "            }\n",
            ),
        ],
        "emit/by_hash.rs" => &[
            "    any |= super::bitcode::opt::v9::feed(h, &mut f);\n",
            "mod hustler;\n",
            "        .chain(hustler::rules(len, fnv))\n",
            "    any |= super::bitcode::opt::hustler::feed(h, &mut f);\n",
            "mod hustler_probe;\n",
            "        if hustler_probe::expand(code, rule) { continue; }\n",
            "    hustler_probe::split(code);\n",
            "    any |= program.as_ref().is_some_and(|p| hustler_probe::feed(&p.code, &mut f));\n",
            "    any |= super::bitcode::opt::tiled::feed(h, &mut f);\n",
            "    any |= super::bitcode::opt::shadow_faces::feed(h, &mut f);\n",
            "    any |= super::bitcode::opt::shadows::feed(h, &mut f);\n",
            "    any |= super::bitcode::opt::march::feed(h, &mut f);\n",
            "    any |= super::bitcode::opt::march_constants::feed(h, &mut f);\n",
            "    any |= super::bitcode::opt::march_depth::feed(h, &mut f);\n",
            "    any |= super::bitcode::opt::march_rows::feed(h, &mut f);\n",
            "    any |= super::bitcode::opt::march_slices::feed(h, &mut f);\n",
            "    any |= super::bitcode::opt::mesh_rows::feed(h, &mut f);\n",
            "    any |= super::bitcode::opt::mesh_allocation::feed(h, &mut f);\n",
            "    any |= super::bitcode::opt::v8::feed(h, &mut f);\n",
            "    any |= super::bitcode::opt::lane_demand::feed(h, &mut f);\n",
            "    any |= super::bitcode::opt::products::feed(h, &mut f);\n",
            "    any |= super::bitcode::opt::zero_tests::feed(h, &mut f);\n",
        ],
        "emit/lower.rs" => &[
            "        let (record, width) = if shift.is_some() && fixed.is_none() && width == 1 {\n            super::bitcode::opt::v9::width(&self.s.m, addr, count)\n                .map_or((record, width), |w| (true, w))\n        } else {\n            (record, width)\n        };\n",
            concat!(
                "                if let Some(r) = super::bitcode::opt::shadow_faces::choose(\n",
                "                    &mut self.s.m, c, name, [x, y, z], [zmaj, ymaj],\n",
                "                ) {\n",
                "                    return float(self, r);\n",
                "                }\n",
            ),
            concat!(
                "            if constant.is_none()\n",
                "                && super::bitcode::opt::march_constants::active()\n",
                "                && self.table_place(src) == Some((0, 800))\n",
                "                && let Some(words) =\n",
                "                    super::bitcode::opt::march_constants::pack(&mut self.s, c, h, at, addr, count)\n",
                "            {\n",
                "                for (k, word) in words.into_iter().enumerate() {\n",
                "                    self.write(inst, Reg::S(code + k as u8), word, None);\n",
                "                }\n",
                "                return Ok(());\n",
                "            }\n",
            ),
            concat!(
                "pub(super) fn tiled_rdna() -> bool {\n",
                "    use std::sync::atomic::Ordering::Relaxed;\n",
                "    HOST_RDNA.load(Relaxed) && !HOST_RDNA2.load(Relaxed)\n",
                "}\n\n",
            ),
            concat!(
                "        let (record, width) = if shift.is_some() && fixed.is_none() {\n",
                "            super::bitcode::opt::shadows::width(&self.s.m, addr, count)\n",
                "                .map_or((record, width), |w| (true, w))\n",
                "        } else {\n",
                "            (record, width)\n",
                "        };\n",
            ),
        ],
        _ => &[],
    };
    if !hooks.is_empty() {
        let mut keyed = Cow::Borrowed(text);
        for &hook in hooks {
            if let Some(at) = keyed.find(hook) {
                keyed.to_mut().replace_range(at..at + hook.len(), "");
            }
        }
        // Only the opted-in, individually keyed programs may append instructions.
        if path == "emit/by_hash.rs" {
            let old = "fn replace_code(code: &mut Vec<u8>) {";
            if let Some(at) = keyed.find(old) {
                keyed.to_mut().replace_range(at..at + old.len(), "fn replace_code(code: &mut [u8]) {");
            }
        }
        return keyed;
    }
    let Some(&(_, digest)) = RENAMED.iter().find(|&&(p, _)| p == path) else {
        return Cow::Borrowed(text);
    };
    if blake3::hash(text.as_bytes()).to_hex().as_str() != digest {
        return Cow::Borrowed(text);
    }
    // Both substitutions preserve byte offsets and cannot overlap. Use the
    // original match positions to avoid a second whole-file allocation.
    let mut key = text.replace("VINT_", "JAXE_");
    for (at, name) in text.match_indices("vint") {
        key.replace_range(at..at + name.len(), "jaxe");
    }
    Cow::Owned(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path};

    #[test]
    fn translator_sources_are_accounted_for() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut dirs = vec![root.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.extension().is_none_or(|ext| ext != "rs") {
                    continue;
                }
                let file = path.strip_prefix(&root).unwrap();
                // Rule tables are keyed per program by emit::rules_for.
                if file == Path::new("key_sources.rs")
                    || file == Path::new("emit/bitcode/opt/placement.rs")
                    || file == Path::new("emit/bitcode/opt/v7.rs")
                    || file == Path::new("emit/bitcode/opt/v9.rs")
                    || file == Path::new("emit/bitcode/opt/v8.rs")
                    || file == Path::new("emit/bitcode/opt/hustler.rs")
                    || file == Path::new("emit/bitcode/opt/hustler/programs.rs")
                    || file == Path::new("emit/bitcode/opt/hustler/loads.rs")
                    || file == Path::new("emit/bitcode/opt/hustler/motion.rs")
                    || file == Path::new("emit/bitcode/opt/hustler/tests.rs")
                    || file == Path::new("emit/bitcode/opt/tiled.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/light_records.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/light_rows.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/march.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/deferred.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/march_constants.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/march_depth.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/march_rows.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/march_slices.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/mesh_allocation.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/mesh_constants.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/mesh_exports.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/mesh_indices.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/mesh_grouped.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/mesh_suffix.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/mesh_outdoor.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/mesh_rows.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/lane_demand.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/products.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/zero_tests.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/zero_chains.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/products_probe.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/checker_rows.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/resolved.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/rows.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/shadow_faces.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/shadows.rs")
                    || file == Path::new("emit/bitcode/opt/tiled/tests.rs")
                    || file == Path::new("emit/sites/table.rs")
                    || file.starts_with("emit/by_hash")
                {
                    continue;
                }
                let text = fs::read_to_string(&path).unwrap();
                assert!(
                    crate::OWN_SOURCES
                        .iter()
                        .any(|&(name, source)| file == Path::new(name) && text == source),
                    "add {} to OWN_SOURCES",
                    file.display()
                );
            }
        }
    }

    #[test]
    fn only_the_reviewed_files_are_remapped() {
        for &(path, hash) in RENAMED {
            let &(_, text) = crate::OWN_SOURCES
                .iter()
                .find(|&&(p, _)| p == path)
                .unwrap();
            assert_eq!(
                blake3::hash(text.as_bytes()).to_hex().as_str(),
                hash,
                "retire {path}"
            );
            assert_ne!(keyed(path, text), text);
            assert_eq!(keyed(path, "// VINT_NEW"), "// VINT_NEW");
        }
    }

    #[test]
    fn experimental_hooks_do_not_hide_edits_to_ordinary_lowering() {
        for (path, old, new) in [
            ("emit/bitcode/opt.rs", "scoped.table(self, b, i", "scoped.table(self, b, 0"),
            ("emit/shader.rs", "self.m.hustler_profile(passes);", "self.m.hustler_profile(0);"),
            ("emit/by_hash.rs", "v9::feed(h, &mut f)", "v9::feed(0, &mut f)"),
            ("emit/shader.rs", "self.m.runtime_v9(passes)", "self.m.runtime_v9(0)"),
            ("emit/lower.rs", "v9::width(&self.s.m, addr, count)", "v9::width(&self.s.m, addr, 0)"),
            ("emit/by_hash.rs", "v8::feed(h, &mut f)", "v8::feed(0, &mut f)"),
            ("emit/shader.rs", "self.m.runtime_v8(passes)", "self.m.runtime_v8(0)"),
            ("emit/by_hash.rs", "hustler::feed(h, &mut f)", "hustler::feed(0, &mut f)"),
            (
                "emit/shader.rs",
                "self.m.deferred_level(passes);",
                "self.m.deferred_level(0);",
            ),
            (
                "emit/shader.rs",
                "self.m.lane_demand(passes);",
                "self.m.lane_demand(0);",
            ),
            (
                "emit/by_hash.rs",
                "lane_demand::feed(h, &mut f)",
                "lane_demand::feed(0, &mut f)",
            ),
            (
                "emit/shader.rs",
                "self.m.products(passes);",
                "self.m.products(0);",
            ),
            (
                "emit/by_hash.rs",
                "products::feed(h, &mut f)",
                "products::feed(0, &mut f)",
            ),
            (
                "emit/shader.rs",
                "self.m.zero_tests(passes);",
                "self.m.zero_tests(0);",
            ),
            (
                "emit/by_hash.rs",
                "zero_tests::feed(h, &mut f)",
                "zero_tests::feed(0, &mut f)",
            ),
            (
                "emit/shader.rs",
                "self.march_slices(passes);",
                "self.march_slices(0);",
            ),
            (
                "emit/by_hash.rs",
                "march_slices::feed(h, &mut f)",
                "march_slices::feed(0, &mut f)",
            ),
            (
                "emit/shader.rs",
                "self.march_depth(passes);",
                "self.march_depth(0);",
            ),
            (
                "emit/by_hash.rs",
                "march_depth::feed(h, &mut f)",
                "march_depth::feed(0, &mut f)",
            ),
            (
                "emit/lower.rs",
                "super::bitcode::opt::march_constants::active()",
                "true",
            ),
            (
                "emit/by_hash.rs",
                "march_constants::feed(h, &mut f)",
                "march_constants::feed(0, &mut f)",
            ),
            (
                "emit/lower.rs",
                "let (record, width) = if shift.is_some() && fixed.is_none()",
                "let (record, width) = if shift.is_some() && fixed.is_some()",
            ),
            (
                "emit/lower.rs",
                "&& !HOST_RDNA2.load(Relaxed)",
                "&& HOST_RDNA2.load(Relaxed)",
            ),
            (
                "emit/shader.rs",
                "self.m.tiled_lighting(self.pixel, passes);",
                "self.m.tiled_lighting(true, passes);",
            ),
            (
                "emit/by_hash.rs",
                "shadows::feed(h, &mut f)",
                "shadows::feed(0, &mut f)",
            ),
            (
                "emit/by_hash.rs",
                "shadow_faces::feed(h, &mut f)",
                "shadow_faces::feed(0, &mut f)",
            ),
            (
                "emit/lower.rs",
                "super::bitcode::opt::shadow_faces::choose(",
                "super::bitcode::opt::shadow_faces::changed(",
            ),
            (
                "emit/by_hash.rs",
                "march_rows::feed(h, &mut f)",
                "march_rows::feed(0, &mut f)",
            ),
            (
                "emit/shader.rs",
                "self.m.march_rows(passes);",
                "self.m.march_rows(0);",
            ),
            (
                "emit/by_hash.rs",
                "mesh_rows::feed(h, &mut f)",
                "mesh_rows::feed(0, &mut f)",
            ),
            (
                "emit/shader.rs",
                "self.m.mesh_rows(passes);",
                "self.m.mesh_rows(0);",
            ),
            (
                "emit/by_hash.rs",
                "mesh_allocation::feed(h, &mut f)",
                "mesh_allocation::feed(0, &mut f)",
            ),
            (
                "emit/shader.rs",
                "self.m.place_ray_values(passes, opt);",
                "self.m.place_ray_values(0, opt);",
            ),
            (
                "emit/shader.rs",
                "self.stage_mesh_allocation(passes, early)",
                "self.stage_mesh_allocation(0, early)",
            ),
            (
                "emit/shader.rs",
                "self.m.light_records(self.pixel, passes);",
                "self.m.light_records(true, passes);",
            ),
            (
                "emit/shader.rs",
                "self.m.light_rows(self.pixel, passes);",
                "self.m.light_rows(true, passes);",
            ),
            (
                "emit/shader.rs",
                "self.resolved_views(passes);",
                "self.resolved_views(0);",
            ),
        ] {
            let &(_, source) = crate::OWN_SOURCES
                .iter()
                .find(|&&(p, _)| p == path)
                .unwrap();
            let changed = source.replacen(old, new, 1);
            assert_ne!(keyed(path, &changed), keyed(path, source), "{path}: {old}");
        }
    }

    #[test]
    fn changed_lowering_has_a_fresh_identity() {
        for path in [
            "lib.rs",
            "emit/lower.rs",
            "emit/compact.rs",
            "emit/mesh_link.rs",
            "emit/mod.rs",
            "emit/bitcode/uniform.rs",
            "emit/bitcode/opt.rs",
            "emit/bitcode/opt/mesh_guards.rs",
            "emit/shader.rs",
            "emit/container.rs",
            "emit/table_words.rs",
            "emit/tuning.rs",
            "emit/by_hash.rs",
        ] {
            let &(_, text) = crate::OWN_SOURCES
                .iter()
                .find(|&&(p, _)| p == path)
                .unwrap();
            let changed = format!("// changed\n{text}");
            assert_eq!(
                keyed(path, &changed),
                format!("// changed\n{}", keyed(path, text))
            );
            if path == "lib.rs" {
                assert_eq!(keyed(path, text), text.replacen("pub use emit::runtime_v9_counts;\n", "", 1));
            } else if !matches!(
                path,
                "emit/mod.rs"
                    | "emit/bitcode/opt.rs"
                    | "emit/shader.rs"
                    | "emit/lower.rs"
                    | "emit/by_hash.rs"
            ) {
                assert_eq!(keyed(path, text), text);
            }
        }
        let mut hash = blake3::Hasher::new();
        for text in crate::sources() {
            hash.update(&(text.len() as u64).to_le_bytes());
            hash.update(text.as_bytes());
        }
        assert_eq!(
            hash.finalize().to_hex().as_str(),
            "2028d354a2aa091912394d6e82d79bd9e6460a1f38f7e683030e2750169578f5"
        );
    }
}
