// SPDX-License-Identifier: MIT
use std::{env, fs, path::PathBuf};
fn main() {
    println!("cargo:rerun-if-env-changed=ALUMINOS_MESA_WORK");
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    println!("cargo:rerun-if-changed={}", manifest.join("../build.rs").display());
    let source_file = manifest.join("source.txt");
    println!("cargo:rerun-if-changed={}", source_file.display());
    let source = fs::read_to_string(source_file).unwrap();
    let work = PathBuf::from(env::var_os("ALUMINOS_MESA_WORK")
        .expect("prepare the pinned native Mesa sources with build_target.py first"));
    assert!(work.is_absolute(), "ALUMINOS_MESA_WORK must be absolute");
    let source = work.join(source.trim());
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // Never let a removed upstream module survive in Cargo's reused OUT_DIR.
    for entry in fs::read_dir(&output).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            fs::remove_dir_all(&path).unwrap();
        } else if path.extension().and_then(|p| p.to_str()) == Some("rs") {
            fs::remove_file(path).unwrap();
        }
    }
    let count = copy_sources(&source, &output);
    assert!(count > 0 && output.join("lib.rs").is_file(), "missing prepared crate root");
    if env::var("CARGO_PKG_NAME").ok().as_deref() == Some("aluminos-mesa-native-nil") {
        let directory = work.join("target-nil");
        let archive = directory.join("libnil_c.a");
        assert!(archive.is_file(), "missing native NIL archive");
        println!("cargo:rerun-if-changed={}", archive.display());
        println!("cargo:rustc-link-search=native={}", directory.display());
        println!("cargo:rustc-link-lib=static=nil_c");
    }
    if env::var("CARGO_PKG_NAME").ok().as_deref() == Some("aluminos-mesa-native-nak") {
        // Bundle the target C implementation with the Rust dependency. The
        // final guest supplies libc, allocation and the explicit runtime hooks.
        let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
        for (directory, library) in [
            ("target-build/src/compiler/nir", "nir"),
            ("target-build/src/compiler", "compiler"),
            ("target-build/src/util", "mesa_util"),
            ("target-build/src/util", "mesa_util_simd"),
            ("target-build/src/util", "mesa_util_clflush"),
            ("target-build/src/util", "mesa_util_clflushopt"),
            ("target-build/src/c11/impl", "mesa_util_c11"),
            ("target-nak-c", "nak_c"),
            ("target-nvk", "nvk"),
            ("target-anv", "anv_native_frontend"),
            ("target-intel-device", "intel_native_device"),
            ("target-build/src/intel/compiler/brw", "intel_compiler"),
            ("target-build/src/intel/compiler/jay", "intel_compiler_jay"),
            ("target-build/src/intel/compiler/gen", "intel_compiler_gen"),
            ("target-build/src/intel/compiler", "intel_compiler_nir"),
            ("target-build/src/intel/isl", "isl"),
            ("target-build/src/intel/isl", "isl_per_hw_ver40"),
            ("target-build/src/intel/isl", "isl_per_hw_ver50"),
            ("target-build/src/intel/isl", "isl_per_hw_ver60"),
            ("target-build/src/intel/isl", "isl_per_hw_ver70"),
            ("target-build/src/intel/isl", "isl_per_hw_ver75"),
            ("target-build/src/intel/isl", "isl_per_hw_ver80"),
            ("target-build/src/intel/isl", "isl_per_hw_ver90"),
            ("target-build/src/intel/isl", "isl_per_hw_ver110"),
            ("target-build/src/intel/isl", "isl_per_hw_ver120"),
            ("target-build/src/intel/isl", "isl_per_hw_ver125"),
            ("target-build/src/intel/isl", "isl_per_hw_ver200"),
            ("target-build/src/intel/isl", "isl_per_hw_ver300"),
            ("target-build/src/intel/isl", "isl_per_hw_ver350"),
            ("target-build/src/intel/isl", "isl_tiled_memcpy"),
            ("target-build/src/intel/isl", "isl_tiled_memcpy_sse41"),
            ("target-build/src/intel/mda", "mda"),
            ("target-build/src/intel/decoder", "intel_decoder"),
            ("target-build/src/intel/decoder", "intel_decoder_gen"),
            ("target-build/src/intel/blorp", "blorp"),
            ("target-build/src/intel/shaders", "intel_shaders"),
            ("target-build/src/vulkan/runtime", "vulkan_lite_runtime"),
            ("target-build/src/vulkan/runtime", "vulkan_instance"),
            ("target-build/src/vulkan/runtime", "vulkan_runtime"),
            ("target-build/src/compiler/spirv", "vtn"),
            ("target-build/src/util", "xmlconfig"),
            ("target-build/src/util/blake3", "blake3"),
            ("target-build/src/vulkan/util", "vulkan_util"),
            ("target-compiler-rust", "compiler_rust_helpers"),
        ] {
            // Meson builds these auxiliary archives only for the x86 ISA.
            if target_arch != "x86_64" && matches!(library,
                "mesa_util_clflush" | "mesa_util_clflushopt" | "isl_tiled_memcpy_sse41") { continue; }
            let whole = ["nvk", "anv_native_frontend", "vulkan_lite_runtime", "vulkan_runtime", "vulkan_instance", "vulkan_util"].contains(&library);
            let directory = work.join(if whole { "target-dispatch" } else { directory });
            let archive = directory.join(format!("lib{library}.a"));
            assert!(archive.is_file(), "missing native compiler archive: {}", archive.display());
            println!("cargo:rerun-if-changed={}", archive.display());
            println!("cargo:rustc-link-search=native={}", directory.display());
            // Mesa's generated dispatch tables use weak entrypoint references.
            // They do not extract implementations from a lazy static archive.
            let modifier = if whole {
                "static:+whole-archive"
            } else { "static" };
            println!("cargo:rustc-link-lib={modifier}={library}");
        }
    }
}

fn copy_sources(source: &std::path::Path, output: &std::path::Path) -> usize {
    let mut count = 0;
    for entry in fs::read_dir(source).expect("prepared Mesa source directory") {
        let path = entry.unwrap().path();
        if path.is_dir() {
            let nested = output.join(path.file_name().unwrap());
            fs::create_dir_all(&nested).unwrap();
            count += copy_sources(&path, &nested);
            continue;
        }
        if path.extension().and_then(|p| p.to_str()) != Some("rs") { continue; }
        println!("cargo:rerun-if-changed={}", path.display());
        let mut text = fs::read_to_string(&path).unwrap();
        if path.file_name().unwrap() == "lib.rs" {
            // The tracked root supplies these crate attributes. Modules keep
            // their original attributes and copyright/license comments.
            text = text.lines().filter(|line| !line.starts_with("#![no_std]")
                && !line.starts_with("#![allow(")).collect::<Vec<_>>().join("\n");
        }
        fs::write(output.join(path.file_name().unwrap()), text).unwrap();
        count += 1;
    }
    count
}
