"""Exports Light-ASD (Junhua-Liao/Light-ASD, MIT) to ONNX for Stream-Record.

Inputs: audio MFCC [1, 4T, 13] (python_speech_features defaults, 100 frames a second) and faces [1, T, 112, 112] grey
0..255 (25 frames a second). Output: talking logits [T] (class 1 of the audio-visual head). The audio encoder's MaxPool3d
is applied by PyTorch to a 4-D tensor as an unbatched pool; it is replaced by the equivalent MaxPool2d so the graph is
batch-correct. Both forms are compared on random inputs before the file is written.
Usage: python export_light_asd.py <Light-ASD checkout> pretrain_AVA_CVPR.model light-asd.onnx
"""
import copy
import sys

import torch
import torch.nn as nn

root, weights, out = sys.argv[1], sys.argv[2], sys.argv[3]
sys.path.insert(0, root)
from model.Model import ASD_Model  # noqa: E402

torch.manual_seed(0)
model = ASD_Model()
fc = nn.Linear(128, 2)
state = torch.load(weights, map_location="cpu", weights_only=True)
model.load_state_dict({k[len("model."):]: v for k, v in state.items() if k.startswith("model.")}, strict=True)
fc.load_state_dict({"weight": state["lossAV.FC.weight"], "bias": state["lossAV.FC.bias"]})
model.eval()
fc.eval()


class Talking(nn.Module):
    def __init__(self, model, fc, pool2d):
        super().__init__()
        self.model, self.fc = model, fc
        if pool2d:
            self.model.audioEncoder.pool1 = nn.MaxPool2d(kernel_size=(1, 3), stride=(1, 2), padding=(0, 1))
            self.model.audioEncoder.pool2 = nn.MaxPool2d(kernel_size=(1, 3), stride=(1, 2), padding=(0, 1))

    def forward(self, audio, faces):
        a = self.model.forward_audio_frontend(audio)
        v = self.model.forward_visual_frontend(faces)
        x = self.model.forward_audio_visual_backend(a, v)
        return self.fc(x)[:, 1]


reference = Talking(copy.deepcopy(model), copy.deepcopy(fc), False).eval()
export = Talking(model, fc, True).eval()
checks = []
with torch.no_grad():
    for t in (10, 25, 50, 73):
        audio = torch.randn(1, 4 * t, 13) * 10
        faces = torch.rand(1, t, 112, 112) * 255
        checks.append(float((reference(audio, faces) - export(audio, faces)).abs().max()))
assert max(checks) < 1e-4, checks
audio = torch.randn(1, 100, 13)
faces = torch.rand(1, 25, 112, 112) * 255
torch.onnx.export(export, (audio, faces), out, input_names=["audio", "faces"], output_names=["talking"],
                  dynamic_axes={"audio": {1: "audio_frames"}, "faces": {1: "frames"}, "talking": {0: "frames"}},
                  opset_version=17, dynamo=False)
print("exported", out)
