use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=assets");
    // Windows takes the icon of the window and of the taskbar from the program itself, and the
    // version it shows in the properties of the file too.
    let version = env!("CARGO_PKG_VERSION");
    let icon = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/revesso.ico");
    let icon = icon.display().to_string().replace('\\', "/");
    let resource = include_str!("assets/revesso.rc")
        .replace("revesso.ico", &icon)
        .replace("@NUMEROS@", &format!("{},0", version.replace('.', ",")))
        .replace("@VERSAO@", version);
    let made = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("revesso.rc");
    let compiled = std::fs::write(&made, resource)
        .map_err(|error| error.to_string())
        .and_then(|()| {
            let compiled = embed_resource::compile(&made, embed_resource::NONE);
            compiled
                .manifest_optional()
                .map_err(|error| error.to_string())
        });
    if let Err(error) = compiled {
        println!("cargo:warning=sem ícone: {error}");
    }
}
