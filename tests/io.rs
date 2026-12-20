use std::cmp::Ordering;
use std::io::{BufReader, Cursor, Read, Write};
use std::str::FromStr;

use synten::io::{
    Anchor, AnchorProvenance, AnchorScore, ArtifactKind, BedIndex, BedParseOptions, BlastTabReader,
    CompressMode, CompressionCodec, GeneRank, IoError, RawHit, SyntenyBlock, create_writer,
    create_writer_for_mode, detect_compression, natsort_cmp, open_reader, read_anchors,
    read_anchors_from_reader, resolve_existing_input_path, resolve_output_path,
    strip_compression_ext, wrap_reader, wrap_writer, write_anchors, write_anchors_to_path,
};
use tempfile::tempdir;

#[test]
fn detects_compression_from_magic_bytes() {
    assert_eq!(
        detect_compression(&[0x28, 0xB5, 0x2F, 0xFD, 0x00]),
        CompressionCodec::Zstd
    );
    assert_eq!(
        detect_compression(&[0x1F, 0x8B, 0x08, 0x00]),
        CompressionCodec::Gzip
    );
    assert_eq!(
        detect_compression(b"Chr1\t0\t100\tg1\n"),
        CompressionCodec::None
    );
    assert_eq!(detect_compression(&[]), CompressionCodec::None);
    assert_eq!(detect_compression(&[0x28, 0xB5]), CompressionCodec::None);
    assert_eq!(detect_compression(&[0x1F]), CompressionCodec::None);
}

#[test]
fn compress_mode_resolves_bulky_and_small_artifacts() {
    assert_eq!(CompressMode::default(), CompressMode::Auto);
    assert_eq!(CompressMode::default_for(false), CompressMode::Auto);
    assert_eq!(CompressMode::default_for(true), CompressMode::None);

    assert_eq!(
        CompressMode::Auto.resolve_for(ArtifactKind::BulkyAlignment),
        CompressionCodec::Zstd
    );
    assert_eq!(
        CompressMode::Zst.resolve_for(ArtifactKind::BulkyAlignment),
        CompressionCodec::Zstd
    );
    assert_eq!(
        CompressMode::Gz.resolve_for(ArtifactKind::BulkyAlignment),
        CompressionCodec::Gzip
    );
    assert_eq!(
        CompressMode::None.resolve_for(ArtifactKind::BulkyAlignment),
        CompressionCodec::None
    );

    for mode in [
        CompressMode::Auto,
        CompressMode::Zst,
        CompressMode::Gz,
        CompressMode::None,
    ] {
        assert_eq!(
            mode.resolve_for(ArtifactKind::SmallSynteny),
            CompressionCodec::None
        );
    }
}

#[test]
fn output_and_input_path_helpers_handle_multi_dot_names() {
    assert_eq!(
        resolve_output_path("A.B.last", CompressionCodec::Zstd),
        std::path::PathBuf::from("A.B.last.zst")
    );
    assert_eq!(
        resolve_output_path("A.B.last.zst", CompressionCodec::Zstd),
        std::path::PathBuf::from("A.B.last.zst")
    );
    assert_eq!(
        resolve_output_path("A.B.last.filtered", CompressionCodec::Gzip),
        std::path::PathBuf::from("A.B.last.filtered.gz")
    );
    assert_eq!(
        resolve_output_path("A.B.last.filtered", CompressionCodec::None),
        std::path::PathBuf::from("A.B.last.filtered")
    );

    assert_eq!(
        strip_compression_ext("A.B.last.zst"),
        std::path::PathBuf::from("A.B.last")
    );
    assert_eq!(
        strip_compression_ext("A.B.last.gz"),
        std::path::PathBuf::from("A.B.last")
    );
    assert_eq!(
        strip_compression_ext("A.B.last"),
        std::path::PathBuf::from("A.B.last")
    );

    let dir = tempdir().unwrap();
    let base = dir.path().join("A.B.last");
    assert_eq!(resolve_existing_input_path(&base), None);

    let gz = dir.path().join("A.B.last.gz");
    std::fs::write(&gz, b"placeholder").unwrap();
    assert_eq!(resolve_existing_input_path(&base), Some(gz.clone()));

    let zst = dir.path().join("A.B.last.zst");
    std::fs::write(&zst, b"placeholder").unwrap();
    assert_eq!(resolve_existing_input_path(&base), Some(zst.clone()));

    std::fs::write(&base, b"placeholder").unwrap();
    assert_eq!(resolve_existing_input_path(&base), Some(base.clone()));
}

#[test]
fn transparent_reader_round_trips_plain_zstd_and_gzip_by_magic_bytes() {
    let dir = tempdir().unwrap();
    let payload = "line1\talpha\nline2\tbeta\nline3\tgamma\n";

    for (codec, wrong_ext_name) in [
        (CompressionCodec::None, "plain.dat"),
        (CompressionCodec::Zstd, "zstd_disguised.txt"),
        (CompressionCodec::Gzip, "gzip_disguised.txt"),
    ] {
        let path = dir.path().join(wrong_ext_name);
        let mut writer = create_writer(&path, codec).unwrap();
        writer.write_all(payload.as_bytes()).unwrap();
        writer.finish().unwrap();

        let mut reader = open_reader(&path).unwrap();
        let mut decoded = String::new();
        reader.read_to_string(&mut decoded).unwrap();
        assert_eq!(decoded, payload);
    }

    // Also verify wrap_writer + wrap_reader on in-memory streams, including empty and 1-byte inputs.
    for codec in [
        CompressionCodec::None,
        CompressionCodec::Zstd,
        CompressionCodec::Gzip,
    ] {
        let mut buf = Vec::new();
        let mut writer = wrap_writer(&mut buf, codec).unwrap();
        writer.write_all(payload.as_bytes()).unwrap();
        writer.finish().unwrap();

        let mut reader = wrap_reader(Cursor::new(buf), "<mem>").unwrap();
        let mut decoded = String::new();
        reader.read_to_string(&mut decoded).unwrap();
        assert_eq!(decoded, payload);
    }

    for tiny in [&b""[..], &b"a"[..], &b"ab"[..], &b"abc"[..]] {
        let mut reader = wrap_reader(Cursor::new(tiny.to_vec()), "<tiny>").unwrap();
        let mut decoded = Vec::new();
        reader.read_to_end(&mut decoded).unwrap();
        assert_eq!(decoded, tiny);
    }
}

#[test]
fn natsort_orders_chromosomes_naturally_and_deterministically() {
    let mut seqids = vec![
        "Chr10",
        "Chr2",
        "Chr1",
        "Chr20",
        "Chr2a",
        "Chr",
        "Chr02",
        "Chr1_10",
        "Chr1_2",
        "10Chr",
        "2Chr",
        "scaffold_99999999999999999999999999999",
        "scaffold_100000000000000000000000000000",
    ];
    seqids.sort_by(|a, b| natsort_cmp(a, b));
    assert_eq!(
        seqids,
        vec![
            "2Chr",
            "10Chr",
            "Chr",
            "Chr1",
            "Chr1_2",
            "Chr1_10",
            "Chr02",
            "Chr2",
            "Chr2a",
            "Chr10",
            "Chr20",
            "scaffold_99999999999999999999999999999",
            "scaffold_100000000000000000000000000000",
        ]
    );

    assert_eq!(natsort_cmp("Chr2", "Chr10"), Ordering::Less);
    assert_eq!(natsort_cmp("Chr10", "Chr2"), Ordering::Greater);
    assert_eq!(natsort_cmp("Chr2", "Chr2"), Ordering::Equal);
}

#[test]
fn bed_index_sorts_naturally_converts_coords_and_reads_compressed_files() {
    let bed_text = "\
# header comment

Chr10\t99\t250\tg_chr10\t0\t+
Chr2\t400\t700\tg_chr2_b\t100\t-\textra_col
Chr2\t100\t200\tg_chr2_a2
Chr2\t100\t350\tg_chr2_a1
Chr1\t0\t50\tg_chr1
";

    let dir = tempdir().unwrap();
    for (codec, filename) in [
        (CompressionCodec::None, "species.bed"),
        (CompressionCodec::Zstd, "species.bed.zst"),
        (CompressionCodec::Gzip, "species.bed.gz"),
    ] {
        let path = dir.path().join(filename);
        let mut writer = create_writer(&path, codec).unwrap();
        writer.write_all(bed_text.as_bytes()).unwrap();
        writer.finish().unwrap();

        let index = BedIndex::from_path(&path, BedParseOptions::default()).unwrap();
        assert_eq!(index.len(), 5);
        assert!(!index.is_empty());

        let ordered_ids: Vec<&str> = index.genes().iter().map(|g| g.gene_id.as_str()).collect();
        assert_eq!(
            ordered_ids,
            vec!["g_chr1", "g_chr2_a1", "g_chr2_a2", "g_chr2_b", "g_chr10"]
        );

        let g1 = index.get("g_chr1").unwrap();
        assert_eq!(g1.seqid, "Chr1");
        assert_eq!(g1.start, 1); // 0 + 1
        assert_eq!(g1.end, 50);
        assert_eq!(g1.span(), 49);
        assert_eq!(g1.rank, GeneRank(0));
        assert_eq!(g1.score, None);
        assert_eq!(g1.strand, None);

        let g2_b = index.get("g_chr2_b").unwrap();
        assert_eq!(g2_b.rank, GeneRank(3));
        assert_eq!(g2_b.start, 401);
        assert_eq!(g2_b.end, 700);
        assert_eq!(g2_b.score.as_deref(), Some("100"));
        assert_eq!(g2_b.strand.as_deref(), Some("-"));

        let g10 = index.by_rank(GeneRank(4)).unwrap();
        assert_eq!(g10.gene_id, "g_chr10");
        assert_eq!(index.rank_of("g_chr10"), Some(GeneRank(4)));
        assert!(index.contains("g_chr10"));
        assert!(!index.contains("missing_gene"));
    }
}

#[test]
fn bed_duplicate_gene_id_fails_by_default_and_uses_last_wins_in_jcvi_compat() {
    let bed_text = "\
# comment on line 1
Chr1\t100\t200\tG1
Chr1\t300\t400\tG2
Chr1\t500\t750\tG1
";

    let err = BedIndex::from_reader(
        BufReader::new(Cursor::new(bed_text.as_bytes())),
        "dup.bed",
        BedParseOptions { jcvi_compat: false },
    )
    .unwrap_err();
    match err {
        IoError::DuplicateGeneId {
            source_name,
            line,
            gene_id,
            first_line,
        } => {
            assert_eq!(source_name, "dup.bed");
            assert_eq!(line, 4);
            assert_eq!(gene_id, "G1");
            assert_eq!(first_line, 2);
        }
        other => panic!("expected DuplicateGeneId, got {other:?}"),
    }

    let compat = BedIndex::from_reader(
        BufReader::new(Cursor::new(bed_text.as_bytes())),
        "dup.bed",
        BedParseOptions { jcvi_compat: true },
    )
    .unwrap();
    // Matches JCVI Bed.order: sorted list has 3 entries, last occurrence of G1 wins in lookup.
    assert_eq!(compat.len(), 3);
    let g1 = compat.get("G1").unwrap();
    assert_eq!(g1.start, 501);
    assert_eq!(g1.end, 750);
    assert_eq!(g1.rank, GeneRank(2));
    assert_eq!(compat.rank_of("G2"), Some(GeneRank(1)));
}

#[test]
fn bed_malformed_rows_fail_fast_with_file_and_one_based_line_number() {
    let cases = [
        ("# c\n\nChr1\t10\t20\n", 3, "fewer than 4"),
        ("Chr1\tnot_an_int\t20\tG1\n", 1, "start"),
        ("Chr1\t10\tnot_an_int\tG1\n", 1, "end"),
        ("Chr1\t100\t50\tG1\n", 1, "end"),
        ("\t10\t20\tG1\n", 1, "seqid"),
        ("Chr1\t10\t20\t\n", 1, "gene_id"),
    ];

    for (input, expected_line, expected_substr) in cases {
        let err = BedIndex::from_reader(
            BufReader::new(Cursor::new(input.as_bytes())),
            "bad.bed",
            BedParseOptions::default(),
        )
        .unwrap_err();
        match err {
            IoError::MalformedBed {
                source_name,
                line,
                message,
            } => {
                assert_eq!(source_name, "bad.bed");
                assert_eq!(line, expected_line, "input: {input:?}");
                assert!(
                    message.contains(expected_substr),
                    "expected {expected_substr:?} in {message:?}"
                );
            }
            other => panic!("expected MalformedBed for {input:?}, got {other:?}"),
        }
    }
}

#[test]
fn blasttab_parser_preserves_raw_ids_order_tail_and_replays_compressed_files() {
    let blast_text = "\
# LAST version 1655
# fields: query, subject, % identity, alignment length, mismatches, gap opens, q. start, q. end, s. start, s. end, evalue, bit score

geneA.1|extra\tgeneB.10|tag\t98.50\t200\t3\t0\t1\t200\t5\t204\t1.0e-50\t350.5
geneA.2\tgeneB.2\t75.25\t150\t30\t2\t10\t159\t20\t169\t0\t180\textra_col_13
";

    let dir = tempdir().unwrap();
    for (codec, filename) in [
        (CompressionCodec::None, "A.B.last"),
        (CompressionCodec::Zstd, "A.B.last.zst"),
        (CompressionCodec::Gzip, "A.B.last.gz"),
    ] {
        let path = dir.path().join(filename);
        let mut writer = create_writer(&path, codec).unwrap();
        writer.write_all(blast_text.as_bytes()).unwrap();
        writer.finish().unwrap();

        // Two independent passes verify disk-spooled replayability.
        let pass1: Vec<RawHit> = BlastTabReader::from_path(&path)
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let pass2: Vec<RawHit> = BlastTabReader::from_path(&path)
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(pass1, pass2);
        assert_eq!(pass1.len(), 2);

        let first = &pass1[0];
        assert_eq!(first.query, "geneA.1|extra");
        assert_eq!(first.subject, "geneB.10|tag");
        assert_eq!(first.pctid, 98.50);
        assert_eq!(first.hitlen, 200);
        assert_eq!(first.nmismatch, 3);
        assert_eq!(first.ngaps, 0);
        assert_eq!(first.qstart, 1);
        assert_eq!(first.qstop, 200);
        assert_eq!(first.sstart, 5);
        assert_eq!(first.sstop, 204);
        assert_eq!(first.evalue, 1.0e-50);
        assert_eq!(first.score, 350.5);
        assert_eq!(first.score_int(), 350);
        assert_eq!(first.line_number, 4);
        assert_eq!(
            first.raw_tail,
            "98.50\t200\t3\t0\t1\t200\t5\t204\t1.0e-50\t350.5"
        );

        let mut emitted = Vec::new();
        first
            .write_with_ids(&mut emitted, "geneA", "geneB.10")
            .unwrap();
        assert_eq!(
            String::from_utf8(emitted).unwrap(),
            "geneA\tgeneB.10\t98.50\t200\t3\t0\t1\t200\t5\t204\t1.0e-50\t350.5\n"
        );

        let second = &pass1[1];
        assert_eq!(second.line_number, 5);
        assert_eq!(second.evalue, 0.0);
        assert_eq!(second.score_int(), 180);
        // Extra columns beyond column 12 are excluded from the canonical 12-column tail.
        assert_eq!(
            second.raw_tail,
            "75.25\t150\t30\t2\t10\t159\t20\t169\t0\t180"
        );
    }
}

#[test]
fn blasttab_parser_supports_arbitrary_length_ids_beyond_256_bytes() {
    let long_query = format!("Q_{}", "a".repeat(320));
    let long_subject = format!("S_{}", "b".repeat(1024));
    assert!(long_query.len() > 256);
    assert!(long_subject.len() > 1024);

    let line =
        format!("{long_query}\t{long_subject}\t99.1\t500\t1\t0\t1\t500\t1\t500\t1e-100\t999\n");
    let mut reader = BlastTabReader::new(BufReader::new(Cursor::new(line.as_bytes())), "long.last");
    let parsed = reader.next_line().unwrap().unwrap();
    assert_eq!(parsed.query, long_query);
    assert_eq!(parsed.subject, long_subject);
    assert_eq!(parsed.score, 999.0);
    assert!(reader.next_line().unwrap().is_none());
}

#[test]
fn blasttab_malformed_rows_fail_fast_with_file_and_one_based_line_number() {
    let cases = [
        (
            "# c\n\nq\ts\t99.0\t100\t0\t0\t1\t100\t1\t100\t1e-20\n",
            3,
            "fewer than 12",
        ),
        (
            "\ts\t99.0\t100\t0\t0\t1\t100\t1\t100\t1e-20\t200\n",
            1,
            "query",
        ),
        (
            "q\t\t99.0\t100\t0\t0\t1\t100\t1\t100\t1e-20\t200\n",
            1,
            "subject",
        ),
        (
            "q\ts\tNaN\t100\t0\t0\t1\t100\t1\t100\t1e-20\t200\n",
            1,
            "pctid",
        ),
        (
            "q\ts\t99.0\tbad\t0\t0\t1\t100\t1\t100\t1e-20\t200\n",
            1,
            "hitlen",
        ),
        (
            "q\ts\t99.0\t100\t0\t0\t1\t100\t1\t100\tinf\t200\n",
            1,
            "evalue",
        ),
        (
            "q\ts\t99.0\t100\t0\t0\t1\t100\t1\t100\t1e-20\tbad\n",
            1,
            "score",
        ),
    ];

    for (input, expected_line, expected_substr) in cases {
        let mut reader =
            BlastTabReader::new(BufReader::new(Cursor::new(input.as_bytes())), "bad.last");
        let err = reader.next_hit().unwrap_err();
        match err {
            IoError::MalformedBlastTab {
                source_name,
                line,
                message,
            } => {
                assert_eq!(source_name, "bad.last");
                assert_eq!(line, expected_line, "input: {input:?}");
                assert!(
                    message.contains(expected_substr),
                    "expected {expected_substr:?} in {message:?}"
                );
            }
            other => panic!("expected MalformedBlastTab for {input:?}, got {other:?}"),
        }
    }
}

#[test]
fn blasttab_streaming_operates_with_bounded_memory_independent_of_stream_size() {
    struct SyntheticBlastStream {
        remaining: usize,
        buf: Vec<u8>,
        pos: usize,
    }

    impl Read for SyntheticBlastStream {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            if self.pos >= self.buf.len() {
                if self.remaining == 0 {
                    return Ok(0);
                }
                self.buf.clear();
                self.pos = 0;
                let batch = self.remaining.min(128);
                for _ in 0..batch {
                    let id = self.remaining;
                    self.remaining -= 1;
                    use std::io::Write as _;
                    writeln!(
                        self.buf,
                        "q_{id}\ts_{id}\t95.0\t120\t6\t0\t1\t120\t1\t120\t1e-30\t200"
                    )?;
                }
            }
            let n = (self.buf.len() - self.pos).min(out.len());
            out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    let total_rows = 100_000usize;
    let stream = SyntheticBlastStream {
        remaining: total_rows,
        buf: Vec::new(),
        pos: 0,
    };
    let mut reader = BlastTabReader::new(BufReader::new(stream), "lastal stdout");

    let mut count = 0usize;
    let mut score_sum = 0i64;
    while let Some(hit) = reader.next_line().unwrap() {
        count += 1;
        score_sum += hit.score_int();
    }

    assert_eq!(count, total_rows);
    assert_eq!(score_sum, (total_rows as i64) * 200);
    // Internal line buffer stays O(single line length), independent of 100k rows (~6 MB).
    assert!(
        reader.line_buffer_capacity() < 4096,
        "line buffer grew unexpectedly: {}",
        reader.line_buffer_capacity()
    );
}

#[test]
fn anchor_score_parses_formats_and_preserves_lifted_provenance() {
    let scanned = AnchorScore::from_str("250").unwrap();
    assert_eq!(scanned, AnchorScore::scanned(250));
    assert_eq!(scanned.provenance, AnchorProvenance::Scanned);
    assert!(!scanned.is_lifted());
    assert_eq!(scanned.to_string(), "250");
    assert_eq!(scanned.with_value(310).to_string(), "310");

    let lifted = AnchorScore::from_str("120L").unwrap();
    assert_eq!(lifted, AnchorScore::lifted(120));
    assert_eq!(lifted.provenance, AnchorProvenance::Lifted);
    assert!(lifted.is_lifted());
    assert_eq!(lifted.to_string(), "120L");
    assert_eq!(lifted.with_value(185), AnchorScore::lifted(185));
    assert_eq!(lifted.with_value(185).to_string(), "185L");

    for bad in ["", "L", "120LL", "120l", "12.5", "abc"] {
        assert!(
            AnchorScore::from_str(bad).is_err(),
            "expected error for {bad:?}"
        );
    }
}

#[test]
fn anchors_round_trip_preserves_blocks_order_l_suffix_and_compressed_reads() {
    let blocks = vec![
        SyntenyBlock::new(vec![
            Anchor {
                query: "A1".to_string(),
                subject: "B1".to_string(),
                score: AnchorScore::scanned(250),
            },
            Anchor {
                query: "A2".to_string(),
                subject: "B2".to_string(),
                score: AnchorScore::lifted(120),
            },
        ]),
        SyntenyBlock::new(vec![Anchor {
            query: "A9".to_string(),
            subject: "B9".to_string(),
            score: AnchorScore::scanned(400),
        }]),
    ];

    let expected_text = "###\nA1\tB1\t250\nA2\tB2\t120L\n###\nA9\tB9\t400\n";

    let mut rendered = Vec::new();
    write_anchors(&mut rendered, &blocks).unwrap();
    assert_eq!(String::from_utf8(rendered).unwrap(), expected_text);

    let dir = tempdir().unwrap();
    let plain_path = dir.path().join("A.B.lifted.anchors");
    write_anchors_to_path(&plain_path, &blocks).unwrap();
    assert_eq!(std::fs::read_to_string(&plain_path).unwrap(), expected_text);
    assert_eq!(read_anchors(&plain_path).unwrap(), blocks);

    for (codec, filename) in [
        (CompressionCodec::Zstd, "A.B.anchors.zst"),
        (CompressionCodec::Gzip, "A.B.anchors.gz"),
    ] {
        let path = dir.path().join(filename);
        let mut writer = create_writer(&path, codec).unwrap();
        write_anchors(&mut writer, &blocks).unwrap();
        writer.finish().unwrap();
        assert_eq!(read_anchors(&path).unwrap(), blocks);
    }

    // Empty anchor list writes 0 bytes and parses back as empty.
    let empty_path = dir.path().join("empty.anchors");
    write_anchors_to_path(&empty_path, &[]).unwrap();
    assert_eq!(std::fs::read_to_string(&empty_path).unwrap(), "");
    assert!(read_anchors(&empty_path).unwrap().is_empty());

    let delimiter_only = read_anchors_from_reader(
        BufReader::new(Cursor::new(b"###\n\n###\n".as_slice())),
        "empty_blocks.anchors",
    )
    .unwrap();
    assert!(delimiter_only.is_empty());
}

#[test]
fn anchors_malformed_rows_fail_fast_with_file_and_one_based_line_number() {
    let cases = [
        ("###\n\nA1\tB1\n", 3, "3"),
        ("###\nA1\tB1\t100\textra\n", 2, "3"),
        ("###\n\tB1\t100\n", 2, "query"),
        ("###\nA1\t\t100\n", 2, "subject"),
        ("###\nA1\tB1\tnot_score\n", 2, "score"),
    ];

    for (input, expected_line, expected_substr) in cases {
        let err =
            read_anchors_from_reader(BufReader::new(Cursor::new(input.as_bytes())), "bad.anchors")
                .unwrap_err();
        match err {
            IoError::MalformedAnchor {
                source_name,
                line,
                message,
            } => {
                assert_eq!(source_name, "bad.anchors");
                assert_eq!(line, expected_line, "input: {input:?}");
                assert!(
                    message.contains(expected_substr),
                    "expected {expected_substr:?} in {message:?}"
                );
            }
            other => panic!("expected MalformedAnchor for {input:?}, got {other:?}"),
        }
    }
}

#[test]
fn create_writer_for_mode_applies_policy_and_parsers_accept_crlf() {
    let dir = tempdir().unwrap();

    let (zst_path, mut w) = create_writer_for_mode(
        dir.path().join("A.B.last.filtered"),
        ArtifactKind::BulkyAlignment,
        CompressMode::Auto,
    )
    .unwrap();
    assert_eq!(zst_path, dir.path().join("A.B.last.filtered.zst"));
    assert_eq!(w.codec(), CompressionCodec::Zstd);
    w.write_all(b"q1\ts1\t99.0\t100\t1\t0\t1\t100\t1\t100\t1e-30\t200\r\n")
        .unwrap();
    w.finish().unwrap();

    // Verify file on disk actually starts with zstd magic bytes.
    let raw_bytes = std::fs::read(&zst_path).unwrap();
    assert_eq!(detect_compression(&raw_bytes), CompressionCodec::Zstd);

    let hits: Vec<RawHit> = BlastTabReader::from_path(&zst_path)
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(
        hits[0].raw_tail,
        "99.0\t100\t1\t0\t1\t100\t1\t100\t1e-30\t200"
    );

    let (anchor_path, mut aw) = create_writer_for_mode(
        dir.path().join("A.B.anchors"),
        ArtifactKind::SmallSynteny,
        CompressMode::Auto,
    )
    .unwrap();
    assert_eq!(anchor_path, dir.path().join("A.B.anchors"));
    assert_eq!(aw.codec(), CompressionCodec::None);
    aw.write_all(b"###\r\nq1\ts1\t200L\r\n").unwrap();
    aw.finish().unwrap();

    let blocks = read_anchors(&anchor_path).unwrap();
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].anchors[0].score, AnchorScore::lifted(200));

    let bed = BedIndex::from_reader(
        BufReader::new(Cursor::new(b"Chr1\t10\t20\tG1\r\n".as_slice())),
        "crlf.bed",
        BedParseOptions::default(),
    )
    .unwrap();
    assert_eq!(bed.get("G1").unwrap().start, 11);
}

#[test]
fn io_parses_and_round_trips_pinned_jcvi_golden_fixtures() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");

    // Cross-species BED natural sort: Chr1 -> Chr2 -> Chr10.
    let bed_a =
        BedIndex::from_path(root.join("cross_small/A.bed"), BedParseOptions::default()).unwrap();
    assert!(!bed_a.is_empty());
    let chr2_rank = bed_a.rank_of("A2g01").unwrap();
    let chr10_rank = bed_a.rank_of("A10g01").unwrap();
    assert!(chr2_rank < chr10_rank);

    // Compressed and plain .last fixtures decode to identical RawHit streams.
    let plain_hits: Vec<RawHit> = BlastTabReader::from_path(root.join("cross_small/A.B.last"))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let zst_hits: Vec<RawHit> = BlastTabReader::from_path(root.join("cross_small/A.B.last.zst"))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let gz_hits: Vec<RawHit> = BlastTabReader::from_path(root.join("cross_small/A.B.last.gz"))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(plain_hits, zst_hits);
    assert_eq!(plain_hits, gz_hits);

    // Anchors round-trip byte-for-byte against pinned JCVI .lifted.anchors.
    for rel in [
        "cross_small/A.B.anchors",
        "cross_small/A.B.lifted.anchors",
        "self_small/S.S.anchors",
        "self_small/S.S.lifted.anchors",
        "edge_cases/zero_anchors/A.B.anchors",
    ] {
        let path = root.join(rel);
        let original = std::fs::read_to_string(&path).unwrap();
        let blocks = read_anchors(&path).unwrap();
        let mut rendered = Vec::new();
        write_anchors(&mut rendered, &blocks).unwrap();
        assert_eq!(
            String::from_utf8(rendered).unwrap(),
            original,
            "anchor round-trip mismatch for {rel}"
        );
    }
}

#[test]
fn io_reports_read_file_write_file_and_corrupt_compressed_stream_errors() {
    let dir = tempdir().unwrap();

    // 1) IoError::ReadFile on nonexistent files across entry points.
    let missing = dir.path().join("does_not_exist.last");
    assert!(matches!(
        open_reader(&missing),
        Err(IoError::ReadFile { path, .. }) if path == missing
    ));
    assert!(matches!(
        BedIndex::from_path(&missing, BedParseOptions::default()),
        Err(IoError::ReadFile { path, .. }) if path == missing
    ));
    assert!(matches!(
        BlastTabReader::from_path(&missing),
        Err(IoError::ReadFile { path, .. }) if path == missing
    ));
    assert!(matches!(
        read_anchors(&missing),
        Err(IoError::ReadFile { path, .. }) if path == missing
    ));

    // 2) IoError::WriteFile on nonexistent parent directory and directory path target.
    let bad_parent = dir.path().join("no_such_subdir/out.filtered");
    assert!(matches!(
        create_writer(&bad_parent, CompressionCodec::None),
        Err(IoError::WriteFile { path, .. }) if path == bad_parent
    ));
    assert!(matches!(
        create_writer(dir.path(), CompressionCodec::Zstd),
        Err(IoError::WriteFile { path, .. }) if path == dir.path()
    ));

    // 3) Corrupt .zst and .gz streams surface IoError cleanly instead of panicking.
    let corrupt_zst = dir.path().join("corrupt.last.zst");
    std::fs::write(
        &corrupt_zst,
        [0x28, 0xB5, 0x2F, 0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00],
    )
    .unwrap();
    let corrupt_gz = dir.path().join("corrupt.last.gz");
    std::fs::write(
        &corrupt_gz,
        [0x1F, 0x8B, 0x08, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00],
    )
    .unwrap();

    for corrupt_path in [&corrupt_zst, &corrupt_gz] {
        let blast_err = match BlastTabReader::from_path(corrupt_path) {
            Ok(mut reader) => reader
                .next_line()
                .expect_err("expected error reading corrupt BlastTab stream"),
            Err(err) => err,
        };
        assert!(
            matches!(blast_err, IoError::Stream { .. } | IoError::ReadFile { .. }),
            "expected Stream/ReadFile IoError for {}, got {blast_err:?}",
            corrupt_path.display()
        );

        let bed_err = BedIndex::from_path(corrupt_path, BedParseOptions::default())
            .expect_err("expected error reading corrupt BED stream");
        assert!(
            matches!(bed_err, IoError::Stream { .. } | IoError::ReadFile { .. }),
            "expected Stream/ReadFile IoError for BED {}, got {bed_err:?}",
            corrupt_path.display()
        );

        let anchor_err =
            read_anchors(corrupt_path).expect_err("expected error reading corrupt anchors stream");
        assert!(
            matches!(
                anchor_err,
                IoError::Stream { .. } | IoError::ReadFile { .. }
            ),
            "expected Stream/ReadFile IoError for anchors {}, got {anchor_err:?}",
            corrupt_path.display()
        );
    }
}
