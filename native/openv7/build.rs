use std::{env, fs, path::PathBuf, process::Command};

/// Builds the vendored OpenV7 VOCALOID7 renderer as a static C++20 library.
pub fn build() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("Cargo manifest directory"));
    let source = root.join("native/openv7");
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo build output directory"));
    let target = env::var("TARGET").expect("Cargo must provide TARGET");
    let windows = target.contains("msvc");
    let apple = target.contains("apple");
    let ios = target.contains("ios");
    let objects = output.join(format!("openv7-obj-{target}"));
    fs::create_dir_all(&objects).expect("create OpenV7 object directory");
    let sources: Vec<PathBuf> = fs::read_dir(source.join("src"))
        .expect("OpenV7 source directory")
        .map(|entry| entry.expect("OpenV7 source entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "cpp"))
        .collect();
    assert!(!sources.is_empty(), "OpenV7 has no source files");
    println!("cargo::rerun-if-changed=native/openv7/build.rs");
    println!("cargo::rerun-if-changed=native/openv7/include");
    println!("cargo::rerun-if-changed=native/openv7/src");

    let library = if windows {
        let mut compiler = find_msvc_tools::find(&target, "cl.exe")
            .expect("VOCALO7 renderer requires MSVC");
        compiler
            .current_dir(&objects)
            .args([
                "/nologo", "/c", "/O2", "/std:c++20", "/EHsc", "/MD", "/MP",
                "/D_USE_MATH_DEFINES", "/D_CRT_SECURE_NO_WARNINGS", "/DNDEBUG", "/DNOMINMAX", "/utf-8",
            ])
            .arg(format!("/I{}", source.join("include").display()))
            .arg(format!("/Fo{}\\", objects.display()))
            .args(&sources);
        let status = compiler.status().expect("run MSVC C++ compiler for OpenV7");
        assert!(status.success(), "OpenV7 C++ compilation failed");
        let compiled: Vec<PathBuf> = sources
            .iter()
            .map(|path| objects.join(format!("{}.obj", path.file_stem().unwrap().to_string_lossy())))
            .collect();
        for object in &compiled {
            assert!(object.is_file(), "OpenV7 did not produce {}", object.display());
        }
        let library = output.join("openv7.lib");
        let mut librarian = find_msvc_tools::find(&target, "lib.exe")
            .expect("VOCALO7 renderer requires MSVC librarian");
        let status = librarian
            .arg("/nologo")
            .arg(format!("/OUT:{}", library.display()))
            .args(&compiled)
            .status()
            .expect("run MSVC librarian for OpenV7");
        assert!(status.success(), "OpenV7 archive failed");
        library
    } else {
        let compiler = env::var_os("CXX")
            .or_else(|| env::var_os("CC"))
            .unwrap_or_else(|| "c++".into());
        let mut command = Command::new(compiler);
        if apple && !ios {
            let arch = if target.starts_with("aarch64") { "arm64" } else { "x86_64" };
            command.args(["-arch", arch]).env(
                "MACOSX_DEPLOYMENT_TARGET",
                env::var_os("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|| "11.0".into()),
            );
        }
        command
            .current_dir(&objects)
            .args([
                "-c", "-O3", "-std=c++20", "-fPIC", "-ffp-contract=off",
                "-DNDEBUG", "-D_USE_MATH_DEFINES", "-D_GNU_SOURCE",
            ])
            .arg(format!("-I{}", source.join("include").display()))
            .args(&sources);
        let status = command.status().expect("run C++ compiler for OpenV7");
        assert!(status.success(), "OpenV7 C++ compilation failed");
        let compiled: Vec<PathBuf> = sources
            .iter()
            .map(|path| objects.join(format!("{}.o", path.file_stem().unwrap().to_string_lossy())))
            .collect();
        for object in &compiled {
            assert!(object.is_file(), "OpenV7 did not produce {}", object.display());
        }
        let library = output.join("libopenv7.a");
        let status = Command::new(env::var_os("AR").unwrap_or_else(|| "ar".into()))
            .current_dir(&objects)
            .arg("crs")
            .arg(&library)
            .args(&compiled)
            .status()
            .expect("run archiver for OpenV7");
        assert!(status.success(), "OpenV7 archive failed");
        library
    };
    let _ = library;
    println!("cargo::rustc-link-search=native={}", output.display());
    println!("cargo::rustc-link-lib=static=openv7");
    if apple {
        println!("cargo::rustc-link-lib=c++");
    } else if !windows {
        println!("cargo::rustc-link-lib=stdc++");
    }
}
