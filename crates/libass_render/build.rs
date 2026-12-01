// Links libass. Either point LIBASS_DIR at a folder containing `lib/ass.lib` (the workspace
// relies on this: the global Cargo config next to this machine's vcpkg tree sets it), or let
// the vcpkg crate find it through VCPKG_ROOT (`vcpkg install libass:x64-windows`, which ships a
// DLL, so VCPKGRS_DYNAMIC must be set for the retry).
fn main() {
    println!("cargo:rerun-if-env-changed=LIBASS_DIR");
    if let Ok(dir) = std::env::var("LIBASS_DIR") {
        println!("cargo:rustc-link-search=native={dir}/lib");
        println!("cargo:rustc-link-lib=ass");
        return;
    }

    // vcpkg's x64-windows triplet installs DLLs and import libraries.
    // SAFETY: Build scripts run single-threaded, so no other thread reads the
    // process environment concurrently.
    unsafe { std::env::set_var("VCPKGRS_DYNAMIC", "1") };
    vcpkg::find_package("libass").expect(
        "libass not found: set LIBASS_DIR to a folder containing lib/ass.lib, or run \
         `vcpkg install libass:x64-windows`",
    );
}
