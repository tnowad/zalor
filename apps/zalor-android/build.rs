//! Makes `libzalor_android.so` smaller without taking anything out of it: the relocation table
//! packed (Android reads that since 6.0) and identical functions kept once.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "android") {
        println!("cargo:rustc-link-arg=-Wl,--pack-dyn-relocs=android");
        println!("cargo:rustc-link-arg=-Wl,--icf=safe");
    }
}
