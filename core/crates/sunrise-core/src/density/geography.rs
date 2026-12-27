//! Seeded, horizontal geography for an opt-in overworld. All distances are in
//! blocks. Columns are independent of generation order and of loaded chunks.
use super::{DensitySampler, SampleError, SamplerContext};
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub enum Field {
    Height,
    Continents,
    Erosion,
    Ridges,
    Temperature,
    Vegetation,
}

#[derive(Debug)]
pub(super) struct Sampler {
    seed: i64,
    field: Field,
    regional: bool,
}

impl Sampler {
    pub(super) fn new(seed: i64, field: Field, regional: bool) -> Self {
        Self {
            seed,
            field,
            regional,
        }
    }
}

impl DensitySampler for Sampler {
    fn sample_value(
        &self,
        _: &mut SamplerContext,
        [x, _, z]: [i32; 3],
    ) -> Result<f32, SampleError> {
        let c = if self.regional {
            regional_column(self.seed, x, z).0
        } else {
            column(self.seed, x, z)
        };
        Ok(c.value(self.field))
    }

    fn pointwise_inputs(&self) -> Option<Vec<&Arc<dyn DensitySampler>>> {
        Some(Vec::new())
    }
}

mod plan;
pub use plan::{Column, column, regional_column};

impl Column {
    pub fn value(self, field: Field) -> f32 {
        match field {
            Field::Height => self.height,
            Field::Continents => self.continents,
            Field::Erosion => self.erosion,
            Field::Ridges => self.ridges,
            Field::Temperature => self.temperature,
            Field::Vegetation => self.vegetation,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::density::graph::{DensityCompiler, DensityGraph, GraphNode};
    use crate::noise::DensityVolume;

    #[test]
    fn compiler_matches_the_plan_for_each_column() {
        let volume = DensityVolume::new([4, 3, 2], [-17, -64, -5], [11, 37, 23]).unwrap();
        let mut graph = DensityGraph::new();
        let fields = [
            Field::Height,
            Field::Temperature,
            Field::Vegetation,
            Field::Continents,
            Field::Ridges,
            Field::Erosion,
        ];
        let roots = fields.map(|f| graph.insert(GraphNode::Geography(f)).unwrap());
        let mut compiler = DensityCompiler::new_seeded(graph, -42, false);
        for (field, id) in fields.into_iter().zip(roots) {
            assert_eq!(compiler.graph().domain_axes(id), Ok(5));
            let sampler = compiler.get_sampler(id).unwrap();
            let mut buf = [0.0; 24];
            sampler
                .sample_volume(&mut SamplerContext::default(), &mut buf, volume)
                .unwrap();
            for (i, ys) in buf.chunks_exact(3).enumerate() {
                let plan = column(-42, -17 + (i % 4) as i32 * 11, -5 + (i / 4) as i32 * 23);
                assert_eq!(ys, &[plan.value(field); 3]);
            }
        }
    }

    #[test]
    fn regional_graph_is_distinct_and_matches_the_plan() {
        let mut graph = DensityGraph::new();
        let v1 = graph.insert(GraphNode::Geography(Field::Height)).unwrap();
        let v2 = graph.insert(GraphNode::Regions(Field::Height)).unwrap();
        assert_ne!(v1, v2);
        let mut compiler = DensityCompiler::new_seeded(graph, 777, false);
        assert_eq!(compiler.graph().domain_axes(v2), Ok(5));
        let sampler = compiler.get_sampler(v2).unwrap();
        for (x, z) in [(0, 0), (-4097, 34000), (25_123_000, -29_999_984)] {
            let v = sampler
                .sample_value(&mut SamplerContext::default(), [x, 75, z])
                .unwrap();
            assert_eq!(v, regional_column(777, x, z).0.height);
        }
        assert_ne!(column(777, 0, 0), regional_column(777, 0, 0).0);
    }

    #[test]
    fn regional_temperatures_vary_across_both_axes_at_the_old_latitude_period() {
        // The old sine wave repeated every 2π × 1640 blocks. Compare low
        // terrain so mountain cooling cannot disguise a repeated band.
        let mut count = 0;
        let mut delta = [0.0_f32; 2];
        for seed in [777, 42, -12345] {
            for i in -8..8 {
                for j in -8..8 {
                    let (x, z) = (i * 2017, j * 2371);
                    let a = regional_column(seed, x, z).0;
                    let b = regional_column(seed, x + 10304, z).0;
                    let c = regional_column(seed, x, z + 10304).0;
                    if a.height.max(b.height).max(c.height) <= 85.0 {
                        count += 1;
                        delta[0] += (a.temperature - b.temperature).abs();
                        delta[1] += (a.temperature - c.temperature).abs();
                    }
                }
            }
        }
        assert!(count > 200);
        assert!(delta.iter().all(|d| d / count as f32 > 0.32));
    }

    #[test]
    fn regional_swamp_erosion_requires_wet_lowlands() {
        let mut wet = 0;
        let mut land = 0;
        let mut variants = 0;
        for i in -32..32 {
            for j in -32..32 {
                let c = regional_column(777, i * 631, j * 643).0;
                if c.height <= 63.0 {
                    continue;
                }
                land += 1;
                // The surface table also checks temperature and continentalness.
                if c.erosion > 0.55 {
                    assert!(c.vegetation > 0.0 && c.height < 92.0);
                    wet += 1;
                }
                if c.ridges > 0.0 {
                    variants += 1;
                }
            }
        }
        assert!(wet > 0 && wet * 8 < land);
        assert!(variants * 10 > land && variants * 2 < land);
    }

    #[test]
    fn open_sea_separates_shores_even_after_island_uplift() {
        // A former land bridge on seed 777. Keep both shores and a clean
        // crossing of at least 1000 blocks, allowing local coastline changes.
        let land = |x| regional_column(777, x, -9024).0.height > 63.0;
        assert!(land(4928) && land(6080));
        assert!(!(4990..5990).any(land));
    }

    #[test]
    fn regions_cover_all_types_and_stay_bounded() {
        let mut seen = [false; 9];
        for x in -15..=15 {
            for z in -15..=15 {
                let (c, kind) = regional_column(777, x * 9240, z * 9240);
                seen[kind as usize] = true;
                assert!((-32.0..=288.0).contains(&c.height));
                assert_eq!((c, kind), regional_column(777, x * 9240, z * 9240));
            }
        }
        assert!(seen.into_iter().all(|v| v));
    }

    #[test]
    fn bounded_across_world_extremes_and_repeatable() {
        for seed in [i64::MIN, -1, 0, i64::MAX] {
            for x in [i32::MIN, -29_999_984, -1, 0, 29_999_984, i32::MAX] {
                let c = column(seed, x, !x);
                assert!((-32.0..=288.0).contains(&c.height));
                for value in [
                    c.temperature,
                    c.vegetation,
                    c.continents,
                    c.ridges,
                    c.erosion,
                ] {
                    assert!((-1.0..=1.0).contains(&value));
                }
                assert_ne!(c, column(!seed, x, !x));
                assert_eq!(c, column(seed, x, !x));
            }
        }
    }
}
