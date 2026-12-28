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
    use rand::SeedableRng;
    use rand::rngs::StdRng;
    use rand_distr::Distribution;
    use rand_distr::Uniform;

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
        /// Burst of edits (from min_edit_count to max_edit_count), of random
        /// length, data length (if fixed_length_mode is set to false, otherwise
        /// all the edits are in-place replacements, no insertions or deletions)
        /// and random spacing between edits
        RandomlySpaced {
            seed: u64,
            min_spacing: u32,
            max_spacing: u32,
            min_length: u32,
            max_length: u32,
            min_data_length: u32,
            max_data_length: u32,
            min_start_pos: u32,
            max_start_pos: u32,
            min_edit_count: usize,
            max_edit_count: usize,
            fixed_length_mode: bool,
        },
        /// A single Edit, randomly generated in the [min_pos,
        /// max_pos+max_length] range, with replaced length between
        /// min_length and max_length, and data length between
        /// min_data_length and max_data_length. PRNG is always
        /// reinitialized with the provided seed.
        SingleRandomEdit {
            seed: u64,
            min_start_pos: usize,
            max_start_pos: usize,
            min_length: usize,
            max_length: usize,
            min_data_length: usize,
            max_data_length: usize,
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
                DeltaGenerator::RandomlySpaced {
                    seed,
                    min_spacing,
                    max_spacing,
                    min_length,
                    max_length,
                    min_data_length,
                    max_data_length,
                    min_start_pos,
                    max_start_pos,
                    min_edit_count,
                    max_edit_count,
                    fixed_length_mode,
                } => {
                    let mut rng = StdRng::seed_from_u64(seed);

                    let start_range =
                        Uniform::new_inclusive(min_start_pos, max_start_pos)
                            .unwrap();
                    let length_range =
                        Uniform::new_inclusive(min_length, max_length).unwrap();
                    let data_range = Uniform::new_inclusive(
                        min_data_length,
                        max_data_length,
                    )
                    .unwrap();
                    let spacing_range =
                        Uniform::new_inclusive(min_spacing, max_spacing)
                            .unwrap();
                    let edit_count_range =
                        Uniform::new_inclusive(min_edit_count, max_edit_count)
                            .unwrap();

                    let start = start_range.sample(&mut rng);
                    let edit_count = edit_count_range.sample(&mut rng);

                    let mut delta = Delta::empty();

                    let mut current_pos = start;
                    for _ in 0..edit_count {
                        let replaced_length = length_range.sample(&mut rng);
                        let data_length = if fixed_length_mode {
                            replaced_length
                        } else {
                            data_range.sample(&mut rng)
                        } as usize;
                        let spacing = spacing_range.sample(&mut rng);

                        let edit = P::new_rich(
                            0,
                            current_pos,
                            current_pos + replaced_length,
                            0,
                            &data_pool[0..data_length],
                        );
                        delta.chunks.push(edit);

                        current_pos += replaced_length + spacing;
                    }

                    delta
                }
                DeltaGenerator::SingleRandomEdit {
                    seed,
                    min_start_pos,
                    max_start_pos,
                    min_length,
                    max_length,
                    min_data_length,
                    max_data_length,
                } => {
                    let mut rng = StdRng::seed_from_u64(seed);

                    let start_range =
                        Uniform::new_inclusive(min_start_pos, max_start_pos)
                            .unwrap();
                    let length_range =
                        Uniform::new_inclusive(min_length, max_length).unwrap();
                    let data_range = Uniform::new_inclusive(
                        min_data_length,
                        max_data_length,
                    )
                    .unwrap();

                    let start = start_range.sample(&mut rng);
                    let length = length_range.sample(&mut rng);
                    let data_length = data_range.sample(&mut rng);

                    let mut delta = Delta::empty();
                    delta.chunks.push(P::new_rich(
                        0,
                        start as u32,
                        (start + length) as u32,
                        0,
                        &data_pool[0..data_length],
                    ));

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
                DeltaGenerator::RandomlySpaced {
                    max_data_length,
                    ..
                } => max_data_length as usize,
                DeltaGenerator::SingleRandomEdit {
                    max_data_length,
                    ..
                } => max_data_length,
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

    /// Alternates deltas rewriting most of the file in large chunks, with
    /// small bursts of local edits.
    ///
    /// The full text is about 100 MB:
    ///   - odd deltas (large) replaces chunks of 1 MB every 1KB, over the whole
    ///     file (with an offsetted start)
    ///   - even deltas (small) hold N edits of 10 bytes each, spaced by 100
    ///     bytes ; each burst is positioned randomly in the file, and N is
    ///     determined by the benchmark parameters
    ///
    /// Goal: checking heterogeneous loads of edits, a bit closer to reality
    /// (this is still very much artificial).
    #[divan::bench(
        args = itertools::iproduct!(
            // delta count
            [5, 100],
            // small edit count
            [10, 100],
            // RNG seed
            [4, 7]
        ).collect::<Vec<(usize, usize, u64)>>()
    )]
    fn bench_monotonic_alternate_large_small_edits(
        bencher: divan::Bencher,
        params: (usize, usize, u64),
    ) {
        let (delta_count, small_edits_count, seed) = params;
        let end = 100000000;

        // WARNING: this PRNG is not reproducible between machines
        //          (but works fine on the same machine).
        //
        // Feel free to fix it.
        let mut rng = StdRng::seed_from_u64(seed);
        let noise_range = Uniform::new_inclusive(0, 10000).unwrap();

        let small_edits_length = 10;
        let small_edits_spacing = 100;
        let small_edits_range_length =
            small_edits_count * (small_edits_length + small_edits_spacing);
        let start_point_range = Uniform::new_inclusive(0, end).unwrap();

        let large_edits_length = 1000000; // 1 MB
        let large_edits_spacing = 1000;

        let generators: Vec<DeltaGenerator> = (0..delta_count)
            .map(|idx| {
                let is_large = idx % 2 == 1;
                let offset = noise_range.sample(&mut rng);

                if is_large {
                    DeltaGenerator::Monotonic {
                        length: large_edits_length,
                        spacing: large_edits_spacing,
                        max_edits: 0,
                        start: offset,
                        end,
                        size_change: 0,
                    }
                } else {
                    let start = offset + start_point_range.sample(&mut rng);
                    DeltaGenerator::Monotonic {
                        length: small_edits_length,
                        spacing: small_edits_spacing,
                        max_edits: 0,
                        start,
                        end: start + small_edits_range_length,
                        size_change: 0,
                    }
                }
            })
            .collect();

        bench_plain(bencher, generators);
    }

    /// Many deltas with one random edit each, scattered over a large file.
    ///
    /// Each delta holds one random edit (which can change the size of the
    /// sequence), at a random position in a 100 MB file. Its length
    /// (replaced and data) is randomly taken between 0 and 10 KB.
    ///
    /// With at most 1000 edits of at most 10 KB over 100 MB, overlaps are
    /// rare and the result has about one edit per delta.
    ///
    /// Goal: testing folding of edits at random positions, with length shifting
    /// due to offsets of size-changing edits. This is similar to folding a
    /// large chain of unrelated changes in one file.
    #[divan::bench(
        args = itertools::iproduct!(
            // delta count
            [10, 100, 1000, 10_000],
            // seed
            [4, 7]
        ).collect::<Vec<(usize, u64)>>()
    )]
    fn bench_random_single_edits_large_file(
        bencher: divan::Bencher,
        params: (usize, u64),
    ) {
        let (delta_count, seed) = params;
        let end = 100000000;

        let mut seeds_rng = StdRng::seed_from_u64(seed);
        let seeds_range = Uniform::new_inclusive(0, u64::MAX).unwrap();

        let seeds: Vec<u64> = (0..delta_count)
            .map(|_| seeds_range.sample(&mut seeds_rng))
            .collect();

        let generators: Vec<DeltaGenerator> = (0..delta_count)
            .map(|idx| DeltaGenerator::SingleRandomEdit {
                seed: seeds[idx],
                min_start_pos: 0,
                max_start_pos: end - 10000,
                min_length: 0,
                max_length: 10000,
                min_data_length: 0,
                max_data_length: 10000,
            })
            .collect();

        bench_plain(bencher, generators);
    }

    /// This is similar to [`bench_random_single_edits_large_file`], but over
    /// a much shorter range: all edits start in the [0; 10 KB] range, are
    /// 0 to 1 KB in length (with potential resize).
    ///
    /// Goal: testing folding of overlapping edits in random order, with offset
    /// management because of size changes.
    #[divan::bench(
        args = itertools::iproduct!(
            // delta count
            [10, 100, 1000, 10_000],
            // seed
            [4, 7]
        ).collect::<Vec<(usize, u64)>>()
    )]
    fn bench_random_single_edits_over_short_range(
        bencher: divan::Bencher,
        params: (usize, u64),
    ) {
        let (delta_count, seed) = params;
        let end = 10000;

        let mut seeds_rng = StdRng::seed_from_u64(seed);
        let seeds_range = Uniform::new_inclusive(0, u64::MAX).unwrap();

        let seeds: Vec<u64> = (0..delta_count)
            .map(|_| seeds_range.sample(&mut seeds_rng))
            .collect();

        let generators: Vec<DeltaGenerator> = (0..delta_count)
            .map(|idx| DeltaGenerator::SingleRandomEdit {
                seed: seeds[idx],
                min_start_pos: 0,
                max_start_pos: end,
                min_length: 0,
                max_length: 1000,
                min_data_length: 0,
                max_data_length: 1000,
            })
            .collect();

        bench_plain(bencher, generators);
    }

    /// N deltas of small random bursts, and a large one rewriting the whole
    /// file, at different positions in the delta chain
    ///
    /// Goal: measuring precisely how the folding algorithm leverages deltas
    /// shadowing the rest of the chain. The higher the large delta, the faster
    /// this benchmark is expected to be.
    ///
    /// The small bursts also lead to fragmentation of the larger edit, but
    /// technically leads to storing it in one big leaf in the case of
    /// edit-tree.
    #[divan::bench(
        args = itertools::iproduct!(
            // delta count
            [100],
            // position of the large edit
            [1, 25, 50, 75, 100],
            // rng seeds
            [4, 7]
        ).collect::<Vec<(usize, usize, u64)>>()
    )]
    fn bench_random_edits_with_one_large(
        bencher: divan::Bencher,
        params: (usize, usize, u64),
    ) {
        let (delta_count, large_edit_pos, seed) = params;
        let end = 100000000;

        // WARNING: this is not reproducible across different machines
        let mut seeds_rng = StdRng::seed_from_u64(seed);
        let seeds_range = Uniform::new_inclusive(0, u64::MAX).unwrap();

        let seeds: Vec<u64> = (0..delta_count)
            .map(|_| seeds_range.sample(&mut seeds_rng))
            .collect();

        let generators: Vec<DeltaGenerator> = (0..delta_count)
            .map(|idx| {
                let is_large = idx == (large_edit_pos - 1);
                let seed = seeds[idx];

                if is_large {
                    DeltaGenerator::SingleEdit {
                        start: 0,
                        end,
                        final_length: end,
                    }
                } else {
                    DeltaGenerator::RandomlySpaced {
                        seed,
                        min_spacing: 0,
                        max_spacing: 100,
                        min_length: 1,
                        max_length: 500,
                        min_data_length: 1,
                        max_data_length: 500,
                        min_start_pos: 0,
                        max_start_pos: end as u32,
                        min_edit_count: 10,
                        max_edit_count: 40,
                        fixed_length_mode: true,
                    }
                }
            })
            .collect();

        bench_plain(bencher, generators);
    }

    /// Similar to [`bench_random_edits_with_one_large`], but with bursts
    /// containing more and larger edits.
    ///
    /// Goal: testing if number and length of edits have an impact on this
    /// benchmark.
    #[divan::bench(
        args = itertools::iproduct!(
            // delta count
            [100],
            // position of the large edit
            [1, 25, 50, 75, 100],
            // rng seeds
            [4, 7]
        ).collect::<Vec<(usize, usize, u64)>>()
    )]
    fn bench_random_numerous_and_long_edits_with_one_large(
        bencher: divan::Bencher,
        params: (usize, usize, u64),
    ) {
        let (delta_count, large_edit_pos, seed) = params;
        let end = 100000000;

        // WARNING: this is not reproducible across different machines
        let mut seeds_rng = StdRng::seed_from_u64(seed);
        let seeds_range = Uniform::new_inclusive(0, u64::MAX).unwrap();

        let seeds: Vec<u64> = (0..delta_count)
            .map(|_| seeds_range.sample(&mut seeds_rng))
            .collect();

        let generators: Vec<DeltaGenerator> = (0..delta_count)
            .map(|idx| {
                let is_large = idx == (large_edit_pos - 1);
                let seed = seeds[idx];

                if is_large {
                    DeltaGenerator::SingleEdit {
                        start: 0,
                        end,
                        final_length: end,
                    }
                } else {
                    DeltaGenerator::RandomlySpaced {
                        seed,
                        min_spacing: 0,
                        max_spacing: 1000,
                        min_length: 1000,
                        max_length: 3000,
                        min_data_length: 1000,
                        max_data_length: 3000,
                        min_start_pos: 0,
                        max_start_pos: end as u32,
                        min_edit_count: 10,
                        max_edit_count: 150,
                        fixed_length_mode: true,
                    }
                }
            })
            .collect();

        bench_plain(bencher, generators);
    }
}
