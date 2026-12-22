"""Makes the YuNet 2023mar input size dynamic for ONNX Runtime; weights and operators are unchanged.

OpenCV's FaceDetectorYN resizes the network to each image; ONNX Runtime needs the symbolic size in the graph instead.
Usage: python yunet_dynamic.py face_detection_yunet_2023mar.onnx face_detection_yunet_2023mar_dynamic.onnx
"""
import sys
import onnx

source, target = sys.argv[1], sys.argv[2]
model = onnx.load(source)
shape = model.graph.input[0].type.tensor_type.shape
for index, name in ((2, "height"), (3, "width")):
    shape.dim[index].ClearField("dim_value")
    shape.dim[index].dim_param = name
for output in model.graph.output:
    output.type.tensor_type.shape.dim[1].ClearField("dim_value")
    output.type.tensor_type.shape.dim[1].dim_param = "anchors_" + output.name
del model.graph.value_info[:]
onnx.checker.check_model(model)
onnx.save(model, target)
