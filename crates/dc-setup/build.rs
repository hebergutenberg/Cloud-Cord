#[path = "../dc-release/src/version_info.rs"]
#[allow(dead_code)]
mod version_info;

fn main() {
    println!("cargo:rerun-if-changed=../../app/assets/branding/gravecord/app/gravecord.ico");
    println!("cargo:rerun-if-changed=../../app/Cargo.toml");
    println!("cargo:rerun-if-changed=../dc-release/src/version_info.rs");
    println!("cargo:rerun-if-changed=setup.rc");
    println!("cargo:rerun-if-changed=setup.manifest.xml");
    println!("cargo:rerun-if-env-changed=CLOUDCORD_BUILD_VERSION");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::copy(
        "../../app/assets/branding/gravecord/app/gravecord.ico",
        out.join("gravecord.ico"),
    )
    .unwrap();
    // The setup carries the version of the app it installs.
    let manifest = std::fs::read_to_string("../../app/Cargo.toml").unwrap();
    let version = version_info::build_version(&manifest).expect("a version in app/Cargo.toml");
    std::fs::write(
        out.join("version.rc"),
        version_info::rc(&version_info::Binary {
            description: "cloudcord Setup",
            internal_name: "cloudcord-setup",
            version: &version,
        }),
    )
    .unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile(
            "setup.rc",
            embed_resource::ParamsIncludeDirs([out.as_path()]),
        )
        .manifest_required()
        .unwrap();
    }
}
