"""Export SAM 2.1-tiny (Apache-2.0) to two ONNX files for football-notes.

- `sam2_encoder.onnx`: `image` [1, 3, 1024, 1024] (RGB resized to a square, ImageNet-normalised)
  -> `image_embed` [1, 256, 64, 64], `high_res_feats_0` [1, 32, 256, 256],
     `high_res_feats_1` [1, 64, 128, 128].
- `sam2_decoder.onnx`: the encoder outputs plus `point_coords` [N, K, 2] (pixels in the
  1024x1024 input) and `point_labels` [N, K] (1 foreground, 0 background, 2/3 box corners)
  -> `masks` [N, 1, 256, 256] logits and `iou` [N, 1]. One mask per prompt (no multimask).

Needs the SAM 2 checkout in tools/export/.cache/sam2 and the checkpoint in .cache/weights.

    uv run --project tools/export tools/export/export_sam2.py
"""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
CACHE = HERE / ".cache"
sys.path.insert(0, str(CACHE / "sam2"))

import numpy as np  # noqa: E402
import onnxruntime as ort  # noqa: E402
import torch  # noqa: E402
from PIL import Image  # noqa: E402
from sam2.build_sam import build_sam2  # noqa: E402
from sam2.sam2_image_predictor import SAM2ImagePredictor  # noqa: E402

CHECKPOINT = CACHE / "weights" / "sam2.1_hiera_tiny.pt"
CONFIG = "configs/sam2.1/sam2.1_hiera_t.yaml"
OUT = ROOT / "models" / "sam2"
FEAT_SIZES = [(256, 256), (128, 128), (64, 64)]


class Encoder(torch.nn.Module):
    def __init__(self, model):
        super().__init__()
        self.model = model

    def forward(self, image):
        backbone_out = self.model.forward_image(image)
        _, vision_feats, _, _ = self.model._prepare_backbone_features(backbone_out)
        if self.model.directly_add_no_mem_embed:
            vision_feats[-1] = vision_feats[-1] + self.model.no_mem_embed
        feats = [f.permute(1, 2, 0).reshape(1, -1, *s) for f, s in zip(vision_feats[::-1], FEAT_SIZES[::-1])][::-1]
        return feats[2], feats[0], feats[1]


class Decoder(torch.nn.Module):
    def __init__(self, model):
        super().__init__()
        self.model = model

    def forward(self, image_embed, high_res_feats_0, high_res_feats_1, point_coords, point_labels):
        sparse, dense = self.model.sam_prompt_encoder(points=(point_coords, point_labels.int()), boxes=None, masks=None)
        masks, iou, _, _ = self.model.sam_mask_decoder(
            image_embeddings=image_embed,
            image_pe=self.model.sam_prompt_encoder.get_dense_pe(),
            sparse_prompt_embeddings=sparse,
            dense_prompt_embeddings=dense,
            multimask_output=False,
            repeat_image=True,
            high_res_features=[high_res_feats_0, high_res_feats_1],
        )
        return masks, iou


def main() -> None:
    if not CHECKPOINT.exists():
        sys.exit(f"missing {CHECKPOINT}; see docs/dev-setup.md")
    model = build_sam2(CONFIG, str(CHECKPOINT), device="cpu", mode="eval")
    OUT.mkdir(parents=True, exist_ok=True)
    enc, dec = Encoder(model).eval(), Decoder(model).eval()

    image = torch.randn(1, 3, 1024, 1024)
    with torch.no_grad():
        embed, hr0, hr1 = enc(image)
        torch.onnx.export(enc, (image,), OUT / "sam2_encoder.onnx", opset_version=17, dynamo=False,
                          input_names=["image"], output_names=["image_embed", "high_res_feats_0", "high_res_feats_1"])
        coords = torch.tensor([[[100.0, 100.0], [300.0, 400.0]]]).repeat(3, 1, 1)
        labels = torch.tensor([[2.0, 3.0]]).repeat(3, 1)
        torch.onnx.export(dec, (embed, hr0, hr1, coords, labels), OUT / "sam2_decoder.onnx", opset_version=17, dynamo=False,
                          input_names=["image_embed", "high_res_feats_0", "high_res_feats_1", "point_coords", "point_labels"],
                          output_names=["masks", "iou"],
                          dynamic_axes={"point_coords": {0: "n", 1: "k"}, "point_labels": {0: "n", 1: "k"},
                                        "masks": {0: "n"}, "iou": {0: "n"}})
    check(model)
    (OUT / "README.md").write_text(
        "# SAM 2.1 tiny\n\nExported by `tools/export/export_sam2.py` from `sam2.1_hiera_tiny.pt`\n"
        "(facebookresearch/sam2, Apache-2.0). Generated files, git-ignored.\n\n" + (__doc__ or ""), encoding="utf-8")


def check(model) -> None:
    """Compares ONNX masks with the PyTorch predictor on a sample frame with box prompts."""
    frame = next((ROOT / "samples" / "frames").glob("*.png"), None)
    if frame is None:
        print("no sample frame; skipped the comparison")
        return
    img = np.asarray(Image.open(frame).convert("RGB"))
    h, w = img.shape[:2]
    boxes = np.array([[1012.8, 890.5, 1060.3, 999.7], [1345.5, 574.9, 1389.4, 659.1], [600.0, 300.0, 700.0, 500.0]], dtype=np.float32)
    pred = SAM2ImagePredictor(model)
    pred.set_image(img)
    want, _, _ = pred.predict(box=boxes, multimask_output=False, return_logits=False)
    want = want.reshape(len(boxes), h, w) > 0.5

    x = np.asarray(Image.fromarray(img).resize((1024, 1024), Image.BILINEAR), dtype=np.float32) / 255.0
    x = ((x - [0.485, 0.456, 0.406]) / [0.229, 0.224, 0.225]).astype(np.float32).transpose(2, 0, 1)[None]
    enc = ort.InferenceSession(str(OUT / "sam2_encoder.onnx"), providers=["CPUExecutionProvider"])
    dec = ort.InferenceSession(str(OUT / "sam2_decoder.onnx"), providers=["CPUExecutionProvider"])
    embed, hr0, hr1 = enc.run(None, {"image": x})
    coords = (boxes.reshape(-1, 2, 2) * [1024 / w, 1024 / h]).astype(np.float32)
    labels = np.tile(np.array([[2, 3]], dtype=np.float32), (len(boxes), 1))
    masks, iou = dec.run(None, {"image_embed": embed, "high_res_feats_0": hr0, "high_res_feats_1": hr1,
                                "point_coords": coords, "point_labels": labels})
    up = torch.nn.functional.interpolate(torch.from_numpy(masks), (h, w), mode="bilinear", align_corners=False)
    got = (up[:, 0] > 0).numpy()
    for i in range(len(boxes)):
        inter, union = (got[i] & want[i]).sum(), (got[i] | want[i]).sum()
        print(f"box {i}: IoU onnx vs torch {inter / max(union, 1):.3f}  (pixels {want[i].sum()}, iou head {iou[i, 0]:.2f})")


if __name__ == "__main__":
    main()
