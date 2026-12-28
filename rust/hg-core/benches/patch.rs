//! Benchmarks for `hg::revlog::patch`.
//!
//! Run with `make rust-benchmark` (or
//! `cargo bench -p hg-core --features bench --bench patch` from the `rust`
//! directory).

fn main() {
    // Runs every function annotated with `#[divan::bench]` in this crate.
    divan::main();
}

/// Contains benchmark components for delta folding performance evaluation.
mod delta_folding {
    use hg::revlog::patch::Delta;
    use hg::revlog::patch::Edit;
    use hg::revlog::patch::PlainEdit;
    use hg::revlog::patch::bench::fold_deltas;

    /// Describes how to generate one synthetic `Delta`.
    enum DeltaGenerator {
        /// Edits of `length` bytes, every `length + spacing` bytes, over
        /// `[start, end)`.
        Monotonic {
            length: usize,
            spacing: usize,
            max_edits: usize, // if 0 = no max
            start: usize,
            end: usize,
            size_change: isize,
        },
        /// A single edit replacing `[start, end)` with `final_length` bytes.
        SingleEdit { start: usize, end: usize, final_length: usize },
    }

    impl DeltaGenerator {
        /// Generates one single delta based on its specification.
        /// Delta might be different at each call (when using RNG for instance).
        /// This gets called once per benchmarking iteration, and thus maps to a
        /// single Delta during that iteration.
        fn generate_delta<'a, P>(&self, data_pool: &'a [u8]) -> Delta<'a, P>
        where
            P: Edit<'a>,
        {
            match *self {
                DeltaGenerator::Monotonic {
                    length,
                    spacing,
                    max_edits,
                    start,
                    end,
                    size_change: _,
                } => {
                    let limit = if max_edits == 0 {
                        usize::MAX
                    } else {
                        max_edits
                    };

                    let mut edits: Vec<P> = (start..end)
                        .step_by(spacing + length)
                        .take(limit)
                        .map(|pos| {
                            P::new_rich(
                                0,
                                pos as u32,
                                (pos + length) as u32,
                                0,
                                &data_pool[0..length],
                            )
                        })
                        .collect();

                    let mut delta = Delta::empty();
                    delta.chunks.append(&mut edits);

                    delta
                }
                DeltaGenerator::SingleEdit { start, end, final_length } => {
                    let mut delta = Delta::empty();
                    delta.chunks.push(P::new_rich(
                        0,
                        start as u32,
                        end as u32,
                        0,
                        &data_pool[0..final_length],
                    ));
                    delta
                }
            }
        }

        /// Size of the data pool this generator needs.
        fn max_data_size(&self) -> usize {
            match *self {
                DeltaGenerator::Monotonic {
                    length,
                    size_change,
                    ..
                } => length.checked_sub_signed(size_change).expect(
                    "Negative size change cannot be larger than edit length",
                ),
                DeltaGenerator::SingleEdit { final_length, .. } => final_length,
            }
        }
    }

    /// Allocate a data pool large enough for every generator.
    fn data_pool_for(generators: &[DeltaGenerator]) -> Vec<u8> {
        let max_size = generators
            .iter()
            .map(DeltaGenerator::max_data_size)
            .max()
            .expect("Call max on empty generator list");
        vec![0u8; max_size]
    }

    /// Turn a list of generators into a closure building one delta per
    /// generator, borrowing their data from `data_pool`.
    fn generators_to_builder<'a, P>(
        generators: Vec<DeltaGenerator>,
        data_pool: &'a [u8],
    ) -> impl Fn() -> Vec<Delta<'a, P>> + Sync + 'a
    where
        P: Edit<'a> + 'a,
    {
        move || {
            generators
                .iter()
                .map(|generator| generator.generate_delta(data_pool))
                .collect()
        }
    }

    /// Execute a benchmark with the provided Delta specification (generators).
    fn bench_plain(bencher: divan::Bencher, generators: Vec<DeltaGenerator>) {
        let data_pool = data_pool_for(&generators);
        let build_deltas =
            generators_to_builder::<PlainEdit>(generators, &data_pool);

        bencher.with_inputs(build_deltas).bench_values(fold_deltas);
    }

    /// This is a sample benchmark for delta folding, which will be replaced
    /// by more complex benchmarking cases in the future.
    /// Each benchmark iteration will create 10 deltas to fold, which in this
    /// case, only contain a single Edit each, that are non-overlapping small
    /// deletions.
    #[divan::bench]
    fn sample_bench(bencher: divan::Bencher) {
        let delta_count = 10;

        let generators: Vec<DeltaGenerator> = (0..delta_count)
            .map(|idx| {
                // N deletions of length 4 (6 -> 2)
                DeltaGenerator::SingleEdit {
                    start: idx * 4,
                    end: idx * 4 + 6,
                    final_length: 2,
                }
            })
            .collect();

        bench_plain(bencher, generators);
    }

    /// Many partially overlapping deltas, and one final delta that removes
    /// everything touched by the previous ones.
    ///
    /// Goal: testing that folding leverages the fact that the highest delta
    /// removes everything else
    ///
    /// Every overlapping delta is a sequence of 4-byte edits spaced by 12 bytes
    /// and repeated until position 1000. The start position is offsetted from
    /// 0, to get partially overlapping deltas.
    ///
    /// The only parameter is the number of deltas in the chain.
    #[divan::bench(
        args = vec![10, 100, 1000, 10000]
    )]
    fn bench_monotonic_then_full_deletion(
        bencher: divan::Bencher,
        params: usize,
    ) {
        let delta_count = params;

        let generators: Vec<DeltaGenerator> = (0..delta_count)
            .map(|idx| {
                if idx != delta_count - 1 {
                    DeltaGenerator::Monotonic {
                        length: 4,
                        spacing: 12,
                        max_edits: 0,
                        start: (2 * idx) % 16,
                        end: 1000,
                        size_change: 0,
                    }
                } else {
                    // full deletion at the end
                    DeltaGenerator::SingleEdit {
                        start: 0,
                        end: 1000,
                        final_length: 1,
                    }
                }
            })
            .collect();

        bench_plain(bencher, generators);
    }

    /// The exact same delta repeated many times. Each one has several edits,
    /// defined by the provided parameters.
    ///
    /// Goal: testing how folding behaves when folding on the exact same range
    /// of information many times
    ///
    /// The updated range is made of many packed edits, without spacing ; this
    /// is similar to having a heavily fragmented delta. Edits are all perfectly
    /// overlapping, so none will be split in the process. The final edit count
    /// should be the same as contained in one delta.
    #[divan::bench(
        args = itertools::iproduct!(
            // delta count
            [10, 1000],
            // edit count
            [10, 100]
        ).collect::<Vec<(usize, usize)>>()
    )]
    fn bench_monotonic_identical(
        bencher: divan::Bencher,
        params: (usize, usize),
    ) {
        let (delta_count, edit_count) = params;

        let edit_length = 4;
        let generators: Vec<DeltaGenerator> = (0..delta_count)
            .map(|_| DeltaGenerator::Monotonic {
                length: edit_length,
                spacing: 0,
                max_edits: 0,
                start: 0,
                end: edit_count * edit_length,
                size_change: 0,
            })
            .collect();

        bench_plain(bencher, generators);
    }

    /// Disjoint deltas, each one in its own window after the previous ones.
    ///
    /// Each delta is a series of 4-byte updates, spaced by 2 bytes. The number
    /// of edits in a delta is a parameter of the benchmark. Each delta is
    /// spaced by 1000 bytes.
    ///
    /// Goal: testing the "append only" case in folding, where everything gets
    /// systematically added at the end of the folded delta, without overlaps
    /// or splits.
    #[divan::bench(
        args = itertools::iproduct!(
            // delta count
            [10, 1000],
            // edit count
            [1, 100]
        ).collect::<Vec<(usize, usize)>>()
    )]
    fn bench_monotonic_spread_out(
        bencher: divan::Bencher,
        params: (usize, usize),
    ) {
        let (delta_count, edit_count) = params;

        let edit_length = 4;
        let edit_spacing = 2;

        let generators: Vec<DeltaGenerator> = (0..delta_count)
            .map(|idx| {
                let range_len = edit_count * (edit_length + edit_spacing);
                let range_spacing = 1000;

                DeltaGenerator::Monotonic {
                    length: edit_length,
                    spacing: edit_spacing,
                    max_edits: 0,
                    start: idx * (range_len + range_spacing),
                    end: idx * (range_len + range_spacing) + range_len,
                    size_change: 0,
                }
            })
            .collect();

        bench_plain(bencher, generators);
    }

    /// Deltas whose edits interleave over the whole range, without touching.
    ///
    /// Each delta has its edits spaced in a way that the resulting fold should
    /// contain: d0.0 d1.0 d2.0 d3.0 ;
    /// with dX.Y being delta number X, edit number Y (in this delta).
    ///
    /// This means that all deltas "overlap" with each other, but without
    /// actually touching.
    ///
    /// Goal: testing the ability of the folder to efficiently insert sequences
    /// of edits in the middle of already folded ones.
    ///
    /// For edit-tree, this means testing both the resuming of search in one
    /// delta, but also insertions over the whole tree, instead of at the start
    /// or end.
    #[divan::bench(
        args = itertools::iproduct!(
            // delta count
            [10, 100],
            // edit count
            [5, 250]
        ).collect::<Vec<(usize, usize)>>()
        )]
    fn bench_monotonic_overlapping_spread(
        bencher: divan::Bencher,
        params: (usize, usize),
    ) {
        let (delta_count, edit_count) = params;

        let edit_length = 4;
        let edit_spacing = 2;

        let delta_edit_spacing = (edit_length + edit_spacing) * delta_count;

        let generators: Vec<DeltaGenerator> = (0..delta_count)
            .map(|idx| {
                let start = idx * (edit_length + edit_spacing);

                DeltaGenerator::Monotonic {
                    length: edit_length,
                    spacing: delta_edit_spacing,
                    max_edits: 0,
                    start,
                    end: start + delta_edit_spacing * edit_count,
                    size_change: 0,
                }
            })
            .collect();

        bench_plain(bencher, generators);
    }

    /// Same interleave scenario as [`bench_monotonic_overlapping_spread`], but
    /// with a twist: once folded, all edits touch their neighbor (there's no
    /// spacing). This means that every time an edit is folded, it should be
    /// merged with existing edits in the current fold.
    ///
    /// Goal: testing folding when always merging edits. In the case of
    /// edit-tree, this means that no new leaf should be created after the
    /// first delta.
    #[divan::bench(
        args = itertools::iproduct!(
            // delta count
            [10, 100],
            // edit count
            [10, 100]
            ).collect::<Vec<(usize, usize)>>()

        )]
    fn bench_monotonic_overlapping_contiguous(
        bencher: divan::Bencher,
        params: (usize, usize),
    ) {
        let (delta_count, edit_count) = params;

        let edit_length = 4;
        let edit_spacing = 0;

        let delta_edit_spacing = (edit_length + edit_spacing) * delta_count;

        let generators: Vec<DeltaGenerator> = (0..delta_count)
            .map(|idx| {
                let start = idx * (edit_length + edit_spacing);

                DeltaGenerator::Monotonic {
                    length: edit_length,
                    spacing: delta_edit_spacing,
                    max_edits: 0,
                    start,
                    end: start + delta_edit_spacing * edit_count,
                    size_change: 0,
                }
            })
            .collect();

        bench_plain(bencher, generators);
    }
}
