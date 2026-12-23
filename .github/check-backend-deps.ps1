# topos-core, topos-protocols, topos-terminal이 UI 라이브러리에 의존하지 않는지 확인합니다.
$tree = cargo --color never tree --locked -p topos-core -p topos-protocols -p topos-terminal -e normal,build --target all --prefix none
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$ui = $tree | Select-String '^(iced|gpui|wgpu|winit|egui|eframe|slint|tauri)' | Sort-Object -Unique
if ($ui) {
    "UI 라이브러리 의존이 있습니다:"
    $ui.Line
    exit 1
}
"UI 라이브러리 의존이 없습니다."
