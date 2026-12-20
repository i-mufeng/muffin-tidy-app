"""Export CLS only, then create a calibration vector from the unmodified HF model."""
import os
import sys
from pathlib import Path

os.environ.update(HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1", HF_HUB_DISABLE_TELEMETRY="1")
import numpy as np
import onnx
import torch
from PIL import Image
from transformers import BitImageProcessor, Dinov2Model


def images():
    y, x = np.indices((256, 256))
    yield Image.fromarray(np.stack([x, y, (x + 3 * y) % 256], axis=-1).astype(np.uint8))
    yield Image.new("RGB", (400, 300), (0, 0, 0))
    yield Image.new("RGB", (224, 224), (80, 80, 80))
    rng = np.random.default_rng(42)
    yield Image.fromarray(rng.integers(0, 256, (357, 231, 3), dtype=np.uint8))


class FixedCrop(torch.nn.Module):
    def __init__(self, model, input_one):
        super().__init__()
        self.model = model
        # Precompute the 518 -> 224 positional interpolation in the original runtime.
        # Only the batch dimension can vary in the native worker.
        emb = model.embeddings
        tokens = emb.patch_embeddings(input_one)
        tokens = torch.cat((emb.cls_token, tokens), dim=1)
        positions = emb.interpolate_pos_encoding(tokens, 224, 224)
        self.register_buffer("positions", positions.detach())

    def forward(self, x):
        patch = self.model.embeddings.patch_embeddings(x)
        cls = self.model.embeddings.cls_token.expand(x.shape[0], -1, -1)
        sequence = torch.cat((cls, patch), dim=1) + self.positions
        out = self.model.encoder(sequence, return_dict=False)[0]
        return self.model.layernorm(out)[:, 0, :]


def export(source, dest):
    torch.set_num_threads(1)
    torch.manual_seed(0)
    model = Dinov2Model.from_pretrained(
        source, local_files_only=True, use_safetensors=True, attn_implementation="eager"
    ).eval()
    processor = BitImageProcessor.from_pretrained(source, local_files_only=True)
    inputs = processor(images=list(images()), return_tensors="pt").pixel_values.contiguous()
    if inputs.shape != (4, 3, 224, 224) or inputs.dtype != torch.float32:
        raise ValueError("unexpected reference tensor")
    with torch.no_grad():
        graph = FixedCrop(model, inputs[:1]).eval()
        expected = model(inputs).last_hidden_state[:, 0, :]
        torch.testing.assert_close(graph(inputs), expected, rtol=1e-5, atol=1e-5)
        unit = torch.nn.functional.normalize(expected, p=2, dim=1)
        if not torch.isfinite(unit).all():
            raise ValueError("nonfinite reference")
        torch.onnx.export(
            graph, inputs[:1], dest / "model.onnx", opset_version=17, dynamo=False,
            input_names=["pixel_values"], output_names=["cls"],
            dynamic_axes={"pixel_values": {0: "batch"}, "cls": {0: "batch"}},
        )
        onnx.checker.check_model(str(dest / "model.onnx"))
        records = [x.numpy().astype("<f4").tobytes() + y.numpy().astype("<f4").tobytes()
                   for x, y in zip(inputs, unit, strict=True)]
        (dest / "reference.bin").write_bytes(records[0])
        (dest / "cases.bin").write_bytes(b"".join(records))


if __name__ == "__main__":
    export(Path(sys.argv[1]), Path(sys.argv[2]))
