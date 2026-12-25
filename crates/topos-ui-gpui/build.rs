// SPDX-License-Identifier: MIT OR Apache-2.0

//! 실행 파일에 이름과 버전을 넣습니다. 파일 속성과 작업 관리자에 표시됩니다.

fn main() {
    let version = env!("CARGO_PKG_VERSION");
    let part = |name| std::env::var(name).unwrap();
    let number = format!(
        "{},{},{},0",
        part("CARGO_PKG_VERSION_MAJOR"),
        part("CARGO_PKG_VERSION_MINOR"),
        part("CARGO_PKG_VERSION_PATCH")
    );
    let rc = format!(
        r#"1 VERSIONINFO
FILEVERSION {number}
PRODUCTVERSION {number}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "041204B0"
    BEGIN
      VALUE "FileDescription", "ToposWeaver"
      VALUE "ProductName", "ToposWeaver"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
      VALUE "OriginalFilename", "topos-weaver-gpui.exe"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x412, 1200
  END
END
"#
    );
    let path = std::path::Path::new(&part("OUT_DIR")).join("version.rc");
    std::fs::write(&path, rc).unwrap();
    embed_resource::compile(path, embed_resource::NONE).manifest_optional().unwrap();
    println!("cargo::rerun-if-changed=build.rs");
}
