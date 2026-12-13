//! Hot-path benchmarks. Run with `cargo bench`; add `-- --quick` for a fast pass.
//!
//! `pack` and `unpack` live in the client binary and cannot be imported, so the
//! tar+zstd benchmarks repeat the same calls (tar::Builder over a zstd level-3
//! encoder, tar::Archive over a zstd decoder). The local-hit benchmark runs the
//! real `cache-tool` binary, so it includes process start-up.

use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use walkdir::WalkDir;

/// Deterministic, incompressible bytes (BLAKE3 in XOF mode).
fn noise(seed: &str, len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    blake3::Hasher::new()
        .update(seed.as_bytes())
        .finalize_xof()
        .fill(&mut out);
    out
}

/// Deterministic, compressible bytes, closer to source text or object code.
fn text(len: usize) -> Vec<u8> {
    let line = b"fn example(value: u32) -> u32 { value.wrapping_mul(31).rotate_left(5) }\n";
    line.iter().copied().cycle().take(len).collect()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cache-tool-bench-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_tree(root: &Path, files: usize, bytes_each: usize) {
    for i in 0..files {
        let dir = root.join(format!("dir{}", i % 20));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("file{i}.rs")), text(bytes_each)).unwrap();
    }
}

/// Same shape as the client: walk, sort, hash path then contents.
fn hash_tree(root: &Path) -> String {
    let mut files: Vec<PathBuf> = WalkDir::new(root)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .collect();
    files.sort();
    let mut hasher = blake3::Hasher::new();
    for path in files {
        hasher.update(path.to_string_lossy().as_bytes());
        hasher.update(&std::fs::read(&path).unwrap());
    }
    hasher.finalize().to_hex().to_string()
}

fn bench_hash(c: &mut Criterion) {
    let mut group = c.benchmark_group("hash_tree");
    for (files, size) in [
        (100usize, 4 * 1024usize),
        (1000, 4 * 1024),
        (100, 256 * 1024),
    ] {
        let root = scratch(&format!("hash-{files}-{size}"));
        make_tree(&root, files, size);
        group.throughput(Throughput::Bytes((files * size) as u64));
        group.bench_function(
            BenchmarkId::from_parameter(format!("{files}files_x_{size}B")),
            |b| b.iter(|| hash_tree(&root)),
        );
        let _ = std::fs::remove_dir_all(&root);
    }
    group.finish();
}

fn pack(src: &Path, dest: &Path) {
    let file = std::fs::File::create(dest).unwrap();
    let encoder = zstd::Encoder::new(file, 3).unwrap();
    let mut archive = tar::Builder::new(encoder);
    archive.append_dir_all("out", src).unwrap();
    let file = archive.into_inner().unwrap().finish().unwrap();
    file.sync_all().unwrap();
}

fn unpack(src: &Path, into: &Path) {
    let file = std::fs::File::open(src).unwrap();
    let decoder = zstd::Decoder::new(file).unwrap();
    tar::Archive::new(decoder).unpack(into).unwrap();
}

fn bench_pack(c: &mut Criterion) {
    let mut group = c.benchmark_group("tar_zstd");
    group.sample_size(20);
    for (label, size) in [("1MiB", 1usize << 20), ("10MiB", 10 << 20)] {
        for kind in ["noise", "text"] {
            let src = scratch(&format!("pack-{label}-{kind}"));
            let data = if kind == "noise" {
                noise(label, size)
            } else {
                text(size)
            };
            std::fs::write(src.join("artifact.bin"), data).unwrap();
            let archive = src.join("..").join(format!(
                "cache-tool-bench-{}-{label}-{kind}.tar.zst",
                std::process::id()
            ));
            group.throughput(Throughput::Bytes(size as u64));
            group.bench_function(BenchmarkId::new(format!("pack_{kind}"), label), |b| {
                b.iter(|| pack(&src, &archive))
            });
            pack(&src, &archive);
            let dest = scratch(&format!("unpack-{label}-{kind}"));
            group.bench_function(BenchmarkId::new(format!("unpack_{kind}"), label), |b| {
                b.iter(|| unpack(&archive, &dest))
            });
            let _ = std::fs::remove_dir_all(&src);
            let _ = std::fs::remove_dir_all(&dest);
            let _ = std::fs::remove_file(&archive);
        }
    }
    group.finish();
}

/// Runs the real client binary: hash a small tree, find the blob in the local
/// cache, unpack the output. Includes process start-up, which is part of what a
/// build step pays.
fn bench_local_hit(c: &mut Criterion) {
    let bin = env!("CARGO_BIN_EXE_cache-tool");
    let project = scratch("hit-project");
    let cache = scratch("hit-cache");
    make_tree(&project.join("src"), 100, 4 * 1024);
    let artifact = project.join("artifact.bin");
    let run = |project: &Path, cache: &Path| {
        let status = Command::new(bin)
            .current_dir(project)
            .args(["--outputs", "artifact.bin", "--cache-dir"])
            .arg(cache)
            .args(["--", "rustc", "--version"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
    };
    // Populate: the first run is a miss and packs the artifact.
    std::fs::write(&artifact, noise("hit", 1 << 20)).unwrap();
    run(&project, &cache);

    let mut group = c.benchmark_group("cli");
    group.sample_size(20);
    group.bench_function("local_hit_1MiB_100_inputs", |b| {
        b.iter_batched(
            || {
                let _ = std::fs::remove_file(&artifact);
            },
            |_| run(&project, &cache),
            BatchSize::PerIteration,
        )
    });
    group.finish();
    assert!(artifact.exists(), "the local hit must restore the output");
    let _ = std::fs::remove_dir_all(&project);
    let _ = std::fs::remove_dir_all(&cache);
}

criterion_group!(benches, bench_hash, bench_pack, bench_local_hit);
criterion_main!(benches);
