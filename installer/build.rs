fn main() {
    // 버전을 package.json에서 읽으므로, 바뀌면 다시 빌드
    println!("cargo:rerun-if-changed=../package.json");
    tauri_build::build()
}
