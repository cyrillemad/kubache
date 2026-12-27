fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=icons/kubache-tester.ico");
        winresource::WindowsResource::new()
            .set_icon("icons/kubache-tester.ico")
            .compile_for("kubache-launcher")
            .expect("embedding the Kubache launcher icon");
    }
}
