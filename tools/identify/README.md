# Speaker identification models

Stream-Record v0.9.0 names speakers after a recording in two local steps, ported from JC-LIVE's post-meeting speaker review:

1. **Voice groups**: the Nemotron speaker turns are described with WeSpeaker ResNet34 voice vectors and grouped across the whole recording (average-linkage clustering, cosine distance 0.18). Meetings with more than eight people keep separate groups.
2. **Talking faces** (video sources only): two-second clips of each group are checked with YuNet (face detection), Light-ASD (which face is talking, from faces and sound together) and SFace (face vectors). A group is linked to a face when at least two clips agree at 70% or more.

Everything runs on the computer with the bundled ONNX Runtime. No audio, video, face or voice vector is uploaded. A vector compares people inside this computer; it is not an identity check.

## Files

The four ONNX files, manifest.json and licenses/ are copied to the Tauri resource directory bundled-identify by prepare-models.mjs. The ONNX files are not committed.

| File | Source | License | SHA-256 |
| --- | --- | --- | --- |
| wespeaker_en_voxceleb_resnet34.onnx | sherpa-onnx release of WeSpeaker VoxCeleb ResNet34 | Apache-2.0 | 5ef208a9da1453335308a6b6f4e6dfbd7e183a38b604de0a57664f45d257fe94 |
| face_detection_yunet_2023mar_dynamic.onnx | opencv_zoo YuNet 2023mar, input made dynamic by yunet_dynamic.py | MIT | 65443783acc01baa71e8d172e0f8270de261f609495d0249c9cd4fe4290d2367 |
| face_recognition_sface_2021dec.onnx | opencv_zoo SFace 2021dec | Apache-2.0 | 0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79 |
| light-asd.onnx | Light-ASD weights (commit ed38c23) exported by export_light_asd.py | MIT | dca12c043eb3489795798733b40f96734683737a9ce39356256466661fd354f5 |

The application verifies each SHA-256 before loading a model.

## Prepare

Copy verified files from a folder that already holds them:

```powershell
node tools/identify/prepare-models.mjs --from <folder>
```

Or download the upstream files, then convert two of them (Python 3.14 with torch 2.16, onnx and onnxruntime):

```powershell
node tools/identify/prepare-models.mjs --download <work-folder>
python tools/identify/yunet_dynamic.py <work-folder>/face_detection_yunet_2023mar.onnx <work-folder>/face_detection_yunet_2023mar_dynamic.onnx
python tools/identify/export_light_asd.py <Light-ASD checkout> <work-folder>/pretrain_AVA_CVPR.model <work-folder>/light-asd.onnx
node tools/identify/prepare-models.mjs --from <work-folder>
```

A different PyTorch or onnx version can write a different light-asd.onnx byte stream; prepare-models.mjs then refuses it because the application pins the shipped SHA-256. Update the pinned hash in app/frontend/src-tauri/src/meeting_ko/identify/mod.rs only after checking the export against PyTorch.

## Checks done on 2026-12-23

- Voice groups against JC-LIVE's post-meeting speaker names on three council recordings kept on the JC-LIVE desktop (sentences JC-LIVE named; B-cubed F1 of sentence groups):

| Recording | Length | People named by JC-LIVE | Nemotron numbers | Voice groups (0.18, small groups joined at 0.45) | Groups shown |
| --- | --- | --- | --- | --- | --- |
| 2026-12-18 plenary | 2.37 h | 15 | 0.878 | 0.956 | 14 |
| 2026-12-10 plenary | 2.08 h | 12 | 0.902 | 0.994 | 11 |
| 2026-12-16 budget committee | 3.69 h | 18 | 0.665 | 0.926 | 33 |

  The reference is JC-LIVE's own result (98.0 to 99.1% precise against official minutes on other meetings), not a human-checked gold set. Voice vectors took 50 to 112 seconds per recording on the desktop CPU after Nemotron (351 to 600 seconds).
- A three-minute council clip (2026-09-11 health and welfare committee replay) through the application code with the bundled models: 2 voice groups, the questioning member linked to his talking face in 7 of 7 observed clips; the answering official had one clip and stayed unlinked under the two-clip rule. 22.8 seconds in total.

- Voice vectors from the Rust features and the ONNX model matched sherpa-onnx 1.13.8 at cosine 1.00000 on two council recordings.
- Three two-second council clips (854x480, 25 fps): the same face tracks as JC-LIVE worker/face_review.py (OpenCV 5.1, PyTorch 2.16), SFace vectors at cosine 1.0000 and Light-ASD talking scores within 0.04.
- The Light-ASD export matched PyTorch within 2.4e-6 for 5 to 100 frames.
