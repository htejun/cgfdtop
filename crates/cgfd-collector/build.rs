use std::env;
use std::path::PathBuf;

use libbpf_cargo::SkeletonBuilder;

const SRC: &str = "src/bpf/main.bpf.c";

fn main() {
    let mut out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR not set"));
    out.push("bpf_skel.rs");

    SkeletonBuilder::new()
        .source(SRC)
        .clang_args(["-I", "src/bpf", "-Wno-compare-distinct-pointer-types"])
        .build_and_generate(&out)
        .expect("BPF skeleton build failed");

    println!("cargo:rerun-if-changed=src/bpf/main.bpf.c");
    println!("cargo:rerun-if-changed=src/bpf/intf.h");
    println!("cargo:rerun-if-changed=src/bpf/vmlinux.h");
}
