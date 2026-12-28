fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // The Linux graphics library is shipped beside the program, so it is looked for there.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN");
    }
}
