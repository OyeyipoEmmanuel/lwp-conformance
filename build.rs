fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=proto");
    // protox compiles the .proto files in Rust, so no protoc install is needed.
    let fds = protox::compile(["service.proto"], ["proto"])?;
    tonic_prost_build::configure()
        .generate_default_stubs(true) // lets the test server implement only what it needs
        .compile_fds(fds)?;
    Ok(())
}
