"""Build a synthetic conv network as ONNX for the ort GPU proof of concept.

Shape and cost loosely mimic a heatmap keypoint model (540x960 input, 58 output
channels at half resolution). Weights are random; only speed and provider
registration matter here.

    uv run --with onnx --with numpy poc/ort-cuda/make_model.py poc/ort-cuda/synthetic.onnx
"""

import sys

import numpy as np
import onnx
from onnx import TensorProto, helper, numpy_helper

rng = np.random.default_rng(0)
nodes, inits = [], []


def conv(name, x, cin, cout, k, stride=1, relu=True):
    w = numpy_helper.from_array((rng.standard_normal((cout, cin, k, k)) * 0.05).astype(np.float32), f"{name}_w")
    b = numpy_helper.from_array(np.zeros(cout, np.float32), f"{name}_b")
    inits.extend([w, b])
    y = f"{name}_out"
    nodes.append(helper.make_node("Conv", [x, w.name, b.name], [y], pads=[k // 2] * 4, strides=[stride, stride]))
    if relu:
        nodes.append(helper.make_node("Relu", [y], [f"{name}_relu"]))
        y = f"{name}_relu"
    return y


x = conv("stem", "input", 3, 64, 3, stride=2)
for i in range(12):
    x = conv(f"body{i}", x, 64, 64, 3)
x = conv("head", x, 64, 58, 1, relu=False)
nodes[-1].output[0] = "heatmaps"

graph = helper.make_graph(
    nodes,
    "synthetic_keypoints",
    [helper.make_tensor_value_info("input", TensorProto.FLOAT, [1, 3, 540, 960])],
    [helper.make_tensor_value_info("heatmaps", TensorProto.FLOAT, [1, 58, 270, 480])],
    inits,
)
model = helper.make_model(graph, opset_imports=[helper.make_opsetid("", 17)])
model.ir_version = 9
onnx.checker.check_model(model)
onnx.save(model, sys.argv[1])
print("wrote", sys.argv[1])
