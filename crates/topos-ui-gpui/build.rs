// SPDX-License-Identifier: MIT OR Apache-2.0

//! 실행 파일에 아이콘, 이름, 버전을 넣습니다. 탐색기, 작업 표시줄, 파일 속성, 작업 관리자에 표시됩니다.

fn main() {
    let version = env!("CARGO_PKG_VERSION");
    let part = |name| std::env::var(name).unwrap();
    let number = format!(
        "{},{},{},0",
        part("CARGO_PKG_VERSION_MAJOR"),
        part("CARGO_PKG_VERSION_MINOR"),
        part("CARGO_PKG_VERSION_PATCH")
    );
    let icon = std::path::Path::new(&part("CARGO_MANIFEST_DIR")).join("../../assets/icons/ToposWeaver.ico");
    println!("cargo::rerun-if-changed={}", icon.display());
    let icon = icon.display().to_string().replace('\\', "/");
    // GPUI는 1번 아이콘을 창 아이콘으로 씁니다. 번호를 바꾸지 마십시오.
    let rc = format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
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
