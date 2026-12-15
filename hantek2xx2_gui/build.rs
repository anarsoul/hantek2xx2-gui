use std::process::Command;

fn main() {
    // The icon of the program file, which Windows shows wherever there is no
    // window to ask: it has to be among the resources of the file.
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .compile()
            .expect("can not put the icon into the program file");
    }

    version();
}

/// `VERSION` for the program: what `git describe` says of the source, or
/// the version of the package where there is no git or no repository of
/// this source.
fn version() {
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    };

    // Git looks for a repository in the folders above too, and finds one
    // that is not of this source where an archive of it was unpacked in a
    // repository of something else, that of a package for one. Ours has
    // this crate in it, and where it is here.
    let folder = format!("{}/", std::env::var("CARGO_PKG_NAME").unwrap());
    let ours = git(&["rev-parse", "--show-prefix"]) == Some(folder)
        && git(&["ls-files", "build.rs"]).as_deref() == Some("build.rs");
    let git = |args: &[&str]| if ours { git(args) } else { None };

    let package = std::env::var("CARGO_PKG_VERSION").unwrap();
    // A tag is the version. Where the commit has none before it, the
    // version of the package with the commit after it.
    let version = git(&["describe", "--tags", "--dirty"])
        .or_else(|| {
            git(&["describe", "--always", "--dirty"]).map(|commit| format!("{package}-g{commit}"))
        })
        .unwrap_or(package);
    println!("cargo:rustc-env=VERSION={version}");

    // Described again after a commit, a checkout, a tag, or a change to the
    // sources, which may make it dirty. --git-path finds the files in a
    // worktree too.
    for path in ["HEAD", "index", "refs/tags", "packed-refs"] {
        if let Some(path) = git(&["rev-parse", "--git-path", path]) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=../hantek2xx2_lib/src");
    println!("cargo:rerun-if-changed=build.rs");
}
