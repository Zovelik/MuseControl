fn main() {
    // Debug builds keep the elements' names, so tests can find them and drive the window
    // with the pointer (src/ui_tests.rs).
    let debug = std::env::var("PROFILE").as_deref() == Ok("debug");
    let config = slint_build::CompilerConfiguration::new().with_debug_info(debug);
    slint_build::compile_with_config("ui/app.slint", config).expect("Slint UI failed to compile");
}
