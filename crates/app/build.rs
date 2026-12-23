fn main() {
    // Only Windows executables carry resources.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // The manifest goes in through a resource script: an absolute
    // /MANIFESTINPUT: linker argument breaks when the path holds a comma.
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=assets/app.ico");
    embed_resource::compile("app.rc", version_macros()).manifest_required().unwrap();
}

/// The package's version for app.rc's version resource: as four numbers
/// and as a string.
fn version_macros() -> [String; 2] {
    let v = env!("CARGO_PKG_VERSION");
    let numbers = v.split(['-', '+']).next().unwrap_or(v).replace('.', ",");
    // windres, the resource compiler of the GNU targets, takes the quotes off
    // a definition unless each has a backslash before it.
    let quote = if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") { "\\\"" } else { "\"" };
    [format!("VERSION_NUMBERS={numbers},0"), format!("VERSION_STRING={quote}{v}{quote}")]
}
