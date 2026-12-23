//! On Windows the C runtime's own part goes into `detour.exe`, as Tauri has it for the window:
//! linked as a DLL it is VCRUNTIME140.dll, which Windows doesn't come with, so a computer
//! without the Visual C++ Redistributable could not start `detour` at all.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    static_vcruntime::metabuild();
}
