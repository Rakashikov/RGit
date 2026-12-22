//! Puts the icon and the version into the .exe, where Windows looks for them.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=assets/rgit.rc");
    println!("cargo:rerun-if-changed=assets/rgit.ico");
    let version = env!("CARGO_PKG_VERSION");
    let numbers = version.split(['-', '+']).next().unwrap_or(version);
    let macros = [
        format!("VERSION_TEXT=\"{version}\""),
        format!("VERSION_NUMBERS={},0", numbers.replace('.', ",")),
    ];
    // Without a resource compiler there is no icon, but still a program.
    embed_resource::compile("assets/rgit.rc", &macros).manifest_optional()?;
    Ok(())
}
