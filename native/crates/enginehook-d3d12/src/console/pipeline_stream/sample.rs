//! The console sample description of a pipeline stream, mapped once to the
//! host `DXGI_SAMPLE_DESC`.
//!
//! The stream builder writes the count as `1 << log2_table[idx - 1]` and the
//! quality as `quality_table[idx - 1]` for MSAA index `idx` 1..=17 (count 1,
//! quality 0 otherwise). Over the whole table the console quality is the log2
//! of the rasterizer (coverage) sample count: `quality == log2(count)` for the
//! plain MSAA modes, `quality > log2(count)` only for the EQAA modes (fewer
//! colour fragments than coverage samples). The texture side never carries a
//! quality: the descriptor builder writes the count from the same log2 table
//! and a zero quality, so a console render target and its pipeline agree on
//! the colour count only.
//!
//! A host PSO must match its targets' `DXGI_SAMPLE_DESC`, and the host targets
//! are created with that count and quality 0. A plain mode is therefore the
//! host count with quality 0: the same number of rasterizer samples, the same
//! colour samples the shaders load, the driver's default pattern (the title
//! sets no programmable positions: no list slot for them is mapped). An EQAA
//! mode has no host equivalent (D3D12 has no separate coverage samples) and is
//! refused by name.

use super::PipelineRefusal;

/// The host `(Count, Quality)` of the console stream's sample description.
pub(super) fn host_sample_desc(count: u32, quality: u32) -> Result<(u32, u32), PipelineRefusal> {
    if !matches!(count, 1 | 2 | 4 | 8 | 16) {
        return Err(PipelineRefusal::Stream("sample-count-unsupported"));
    }
    let colour_log2 = count.trailing_zeros();
    match quality.cmp(&colour_log2) {
        core::cmp::Ordering::Equal => Ok((count, 0)),
        // More coverage samples than colour fragments: console EQAA.
        core::cmp::Ordering::Greater => Err(PipelineRefusal::Stream("sample-coverage-eqaa-unported")),
        // The builder never writes fewer coverage samples than colour samples.
        core::cmp::Ordering::Less => Err(PipelineRefusal::Stream("sample-quality-unknown")),
    }
}
