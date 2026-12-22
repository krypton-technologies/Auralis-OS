// build.rs for Auralis OS
// This script runs during cargo build to configure the output

fn main() {
    // Use the custom linker script
    println!("cargo:rerun-if-changed=linker.ld");
    println!("cargo:rustc-link-arg=linker.ld");
}