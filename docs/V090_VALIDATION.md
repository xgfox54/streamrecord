# Stream-Record v0.9.0 검증

검증일: 2026-12-23(한국 시간). Windows 11 데스크톱(RTX 4060), Node.js 24.22.1, Rust 1.98.1, Visual Studio 18 Build Tools, Vulkan SDK 1.4.363.0.

## JC-LIVE에서 옮긴 기능과 근거

기준: JC-LIVE 데스크톱 저장소 `728ff0c`(2026-12-19), GitHub main `beff96c`(같은 내용). Stream-Record v0.8.2가 참고한 11월 18일 소스 이후의 변경을 확인함.

| Stream-Record 기능 | JC-LIVE 근거 | 옮긴 방식 |
| --- | --- | --- |
| 무음·지어낸 문장 거르기 | src/silence-filter.mjs, src/speech-activity.mjs(6253752, b15eb2f, 45436cf) | Rust `meeting_ko/speech_filter.rs`. Whisper 디코딩 전 -65dBFS 무음 건너뛰기, 디코딩 후 문장 거르기·잘라 내기 |
| 녹음 후 목소리 그룹 | worker/speaker_offline.py(리뷰 v13, 8782a5f) | sherpa-onnx 대신 같은 WeSpeaker ONNX 모델을 Rust ONNX Runtime으로 실행. Nemotron 구간을 평균 연결 군집으로 다시 묶음 |
| 발언 내용으로 이름 후보 | src/final-speakers.mjs의 자기소개·발언 요청 규칙 | TypeScript `speaker-names.ts`. 공식 명단 대조는 없으므로 동사형·조사 뒤 단어를 이름에서 제외 |
| 말하는 얼굴 확인 | worker/face_review.py, src/face-review.mjs(d3a0009) | YuNet·SFace·Light-ASD를 ONNX로 Rust에서 실행. 판정 기준(말하는 정도 0 초과, 얼굴 크기 4% 이상, 두 장면 이상·70% 이상 일치) 유지 |
| 목소리·얼굴 기억 | review_state의 speaker-profiles, face-profiles | 이름을 정하고 본인 동의를 확인한 경우만 저장. Windows DPAPI로 암호화 |
| 참여자별 발언 묶음 | DESIGN.md ‘같은 참여자의 연속 구간을 한 문단으로’ | 받아쓰기의 참여자 색 막대와 참여자 선택 |

## 받아쓰기 품질

- 단위 시험: JC-LIVE `test/silence-filter.test.mjs`의 사례를 Rust 시험으로 옮겨 통과(4개 시험).
- JC-LIVE 운영 DB 표본 비교: JC-LIVE가 무음 환각으로 거른 문장 3,000개 중 2,997개를 같은 규칙으로 걸렀음. 남은 3개는 안건 제목 반복 1개(Stream-Record는 안건 제목을 Whisper에 전달하지 않아 해당 규칙을 옮기지 않음)와 정회 중 ‘네.’ 2개. JC-LIVE가 저장한 문장 6,000개 중 53개(0.9%)를 걸렀음. 53개는 화자 근거가 없는 짧은 인사말이며, 소리 크기 자료가 없어 -50dBFS로 가정한 결과임.
- 실제 회의 녹음으로 받아쓰기 정확도가 몇 %p 올랐는지는 측정하지 않았음.

## 참여자 구분

목소리 벡터: Rust 특징 추출과 ONNX 모델의 결과가 sherpa-onnx 1.13.8 결과와 코사인 1.00000으로 일치(의회 녹음 2개 구간).

JC-LIVE 데스크톱에 남아 있는 의회 녹음 3건으로 문장 묶음 정확도(B-cubed F1)를 비교함. 기준은 JC-LIVE 종료 후 발언자 검토가 이름을 붙인 문장임. 이 기준은 다른 회의의 공식 회의록 대조에서 98.0~99.1% 정확했던 JC-LIVE 결과이며 사람이 확인한 정답은 아님.

| 회의 | 길이 | JC-LIVE가 이름 붙인 사람 | Nemotron 번호 | v0.9.0 목소리 그룹 | 표시한 그룹 |
| --- | --- | --- | --- | --- | --- |
| 2026-12-18 본회의 | 2.37시간 | 15명 | 0.878 | 0.956 | 14개 |
| 2026-12-10 본회의 | 2.08시간 | 12명 | 0.902 | 0.994 | 11개 |
| 2026-12-16 예산결산특별위원회 | 3.69시간 | 18명 | 0.665 | 0.926 | 33개 |

- 군집 거리 0.18은 세 회의에서 0.15~0.30을 비교해 평균이 가장 높은 값으로 정함. 15초 미만 그룹은 거리 0.45 이내의 큰 그룹에 합침. 이 단계가 없으면 예산결산특별위원회가 261개 그룹으로 나뉨.
- 처리 시간(데스크톱 CPU): Nemotron 351~600초, 목소리 벡터 50~112초.

## 얼굴 확인

- JC-LIVE `worker/face_review.py`(OpenCV 5.1, PyTorch 2.16)와 Rust 구현을 같은 의회 영상 2초 장면 3개로 비교: 얼굴 추적 결과 같음, SFace 벡터 코사인 1.0000, Light-ASD 말하는 정도 차이 0.04 이하.
- Light-ASD ONNX 변환: PyTorch 결과와 최대 차이 2.4e-6(5~100프레임).
- 앱 코드 전체 시험(`real_video_groups_voices_and_links_talking_faces`): 2026-09-11 보건복지안전위원회 다시보기 3분 영상, 목소리 그룹 2개. 질의한 위원은 관찰한 장면 7개 모두 같은 얼굴로 연결됨. 답변한 실장은 말하는 얼굴 장면이 1개라 두 장면 기준에 따라 연결하지 않음. 전체 22.8초.
- 얼굴 확인은 영상 파일을 받아쓴 기록에서만 동작함. 마이크·PC 소리·YouTube 녹음은 영상이 없어 목소리로만 나눔.

## 보안 점검과 수정

별도 점검 결과(`work/security-review/FINDINGS.md`, 저장소 밖)에서 우선 항목을 수정함.

| 항목 | 수정 |
| --- | --- |
| `open_external_url`이 URL을 `cmd /C start`에 전달 | https·허용 호스트만 받고 셸 없이 기본 브라우저로 엶 |
| 임의 경로 읽기·쓰기 명령(`read_audio_file`, `save_transcript`)과 화면에서 쓰지 않는 레거시 명령 17개 | 삭제하거나 화면 명령 목록에서 제외 |
| 파일 가져오기가 선택 창을 거치지 않은 경로도 처리 | 선택 창에서 등록한 파일만 허용. FFmpeg에 `-protocol_whitelist file,pipe` 적용 |
| 동봉 FFmpeg 8.0.1의 CVE(CVE-2026-8461 등)와 해시 없는 빌드 내려받기 | FFmpeg 9.1, 압축 파일·실행 파일 SHA-256 고정 |
| 내장 요약 GGUF를 `resolve/main`에서 받고 크기만 확인 | 커밋 고정 주소와 SHA-256 확인(값은 Hugging Face API와 대조) |
| 출시 빌드가 PATH·작업 폴더의 FFmpeg, 환경 변수의 llama-helper를 사용할 수 있음 | 출시 빌드는 앱 폴더의 실행 파일만 사용 |
| 의존성 권고 | serde_json 1.0.157, tokio 1.53.3, url 2.5.9 등 Rust 9개, Next.js 16.4.5, zod 4.6.7 등 npm. npm audit 0건 |
| 웹뷰 CSP | `object-src 'none'`, `base-uri 'self'`, `form-action 'none'` 추가 |
| 템플릿 ID 경로 결합 | 구분자·`..`·제어 문자 거부 |

목소리·얼굴 정보는 개인정보에 해당할 수 있어 본인 동의 확인란을 거쳐야 저장하며, 파일은 DPAPI로 암호화함. 법적 판단은 담당 부서 확인이 필요함. 남은 낮은 위험: SQLite 3.46.0(sqlx 0.9 전환 필요, OSV 예외 2027-03-31 만료), 레거시 평문 API 키 저장(화면에서 읽는 명령은 제거).

## 시험 결과

| 시험 | 결과 |
| --- | --- |
| Rust 단위 시험(`cargo test --release --features vulkan --lib`) | 400개 통과, 실패 1개, 무시 17개. 실패 1개는 저장소에 없는 HE-AAC 시험 음원을 요구하는 기존 시험 |
| 실제 영상 전체 시험(무시 표시, 직접 실행) | 통과 |
| 오프라인 회귀 시험(`tests/stream-record.cjs`) | 76개 통과(새 시험 4개 포함) |
| UI 세션 시험(`tests/stream-record-ui.cjs`) | 87개 통과 |
| 참여자 화면 브라우저 시험(`tests/participants-browser.cjs`) | 8개 확인 통과. 1280·768·375px axe 위반 0건 |
| TypeScript 검사 | 통과 |
| ESLint(`npm run lint`) | 실패(오류 171건). 이번에 바꾼 화면 파일 14개의 오류 34건·경고 수는 v0.8.4 원본과 같고, 나머지 137건은 바꾸지 않은 파일에서 나옴. 새 파일 2개는 오류 0건, 참여자 사진 `<img>` 경고 2건 |
| 다른 브라우저 시험 | v0.8.4 원본에서도 같은 시험이 실패함(이전 화면 기준이거나 저장소 밖 도구 필요). 결과가 달라진 시험 없음 |

문장 검사(`Test-Slop.ps1`): README와 배포 노트에 새로 쓴 문장은 지적 없음. 남긴 항목은 참여자 화면 툴팁에서 사용 조건을 설명하는 ‘들을 수 있습니다’·‘사용할 수 있습니다’ 3곳, 버튼 이름 ‘번호로 되돌리기’, 기존 디자인 용어 ‘제주 3색’임.

## 설치 파일과 실행 확인

- `npm run tauri:build:vulkan`으로 NSIS 설치 파일 생성. 설치 파일을 풀어 FFmpeg 9.1(SHA-256 `ed8f66cb877087a96f5bbb40a2944f0e764f2ad8870d5cb647360d912e62bc07`), 모델 4개(`bundled-identify`), 기존 Whisper·Nemotron·Vulkan·ONNX Runtime 파일의 해시를 확인함.
- 풀어 낸 실행 파일을 이 PC에서 실행해 v0.9.0 표시, 참여자 탭, 기억한 참여자 목록(DPAPI 파일 읽기)을 확인하고 앱의 종료 버튼으로 닫음. 설치본 교체와 실제 마이크 녹음은 하지 않음.
- 빌드 중 확인한 문제: npm 스크립트가 PATH 앞에 넣는 `node_modules/.bin/rc`(npm 패키지)를 CMake가 리소스 컴파일러로 사용해 실패함. `RC` 환경 변수에 Windows SDK의 rc.exe를 지정해 해결. `tauri-vulkan.js`가 Windows의 `Path` 변수를 덮어쓰던 문제도 수정함.

## 남은 항목

- 실제 회의의 받아쓰기 정확도 개선 폭, 장시간 녹음, Windows 10 실기기, 설치본 교체 후 업데이트 흐름은 이번에 확인하지 않음.
- 목소리 그룹은 같은 사람이 둘 이상의 그룹으로 나뉠 수 있음(예산결산특별위원회 18명이 33개). 참여자 탭에서 합쳐야 함.
- 얼굴 확인은 영상 파일에서만 동작하며 YouTube 녹음의 영상은 쓰지 않음.
- 앱의 자동 업데이트 확인은 GitLab 배포 정보를 읽음. GitHub에만 올린 v0.9.0은 기존 설치본에 업데이트 알림으로 나타나지 않음.
