# ToposWeaver에서 고친 점

crates.io에 MIT OR Apache-2.0으로 배포된 `vnc-rs` 0.6.1(저장소 커밋 `24aa007`)의 소스입니다. 예제는 넣지 않았습니다.

원본 저장소는 2026-12-24에 라이선스를 MITNC-1.1로 바꿨습니다. **그 뒤의 코드와 원본 저장소의 PR은 가져오지 않습니다.** 필요한 기능은 [RFB 규격](https://github.com/rfbproto/rfbproto)을 보고 직접 만듭니다.

- `src/client/clipboard.rs`를 추가했습니다. 확장 클립보드(Extended Clipboard, 0xC0A1E5CE)로 UTF-8 글을 주고받습니다.
- 확장 클립보드를 쓰지 않는 서버와는 글을 Latin-1로 주고받습니다. Latin-1에 없는 글자가 있으면 예전처럼 UTF-8로 보냅니다.
- 서버가 1 MiB보다 큰 글을 보내도 연결을 끊지 않고 그 글만 버립니다.
- 기록(trace)에는 클립보드 내용 대신 길이만 남깁니다.
- `Cargo.toml`에서 예제용 의존성과 profile을 빼고, 그 의존성을 쓰는 문서 예제는 컴파일하지 않게 했습니다.
