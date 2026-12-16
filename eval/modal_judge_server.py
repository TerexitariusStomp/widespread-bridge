"""Modal serving deployment for the pinned deliberate-v2 judge artifact.

Deploy from the repository root with:

    modal deploy eval/modal_judge_server.py

The Modal secret `wide-judge-cert-v2` must contain `MODEL_API_KEY`. Proxy
credentials stay outside the repository. The server downloads the immutable
Hugging Face revision below into the persistent `more-deliberate-judge-cache`
volume and serves it with vLLM's OpenAI-compatible API.
"""

import json
import os
import subprocess
from pathlib import Path

import modal

MODEL_ID = "Terexitarius2/more-gptoss-deliberate-v2"
MODEL_REVISION = "b940f14f3a9e0ceba25f8e8eaa75e01767dc32ad"
SERVED_MODEL = "more-gptoss-deliberate-v2"
VLLM_PORT = 8000
VLLM_IMAGE = "public.ecr.aws/whitecircle/halo@sha256:d52223b873a9e58f281591b1fb1f149d8fd5a75da2ed44ddb6cf18c729f930db"  # vllm-0.32.0-1.3.0

app = modal.App("wide-judge-cert-deliberate-v2")
image = (
    modal.Image.from_registry(VLLM_IMAGE, add_python="3.12")
    .pip_install("modal==1.7.0", "huggingface_hub==1.4.1")
    .entrypoint([])
)
model_api_secret = modal.Secret.from_name("wide-judge-cert-v2", required_keys=["MODEL_API_KEY"])
model_volume = modal.Volume.from_name("more-deliberate-judge-cache", create_if_missing=True)


@app.function(
    image=image,
    gpu=os.environ.get("MODAL_GPU", "A100-80GB"),
    cpu=8,
    memory=32768,
    secrets=[model_api_secret],
    volumes={"/models": model_volume},
    min_containers=0,
    max_containers=1,
    scaledown_window=600,
    timeout=30 * 60,
)
@modal.concurrent(max_inputs=8, target_inputs=2)
@modal.web_server(VLLM_PORT, startup_timeout=20 * 60, requires_proxy_auth=True)
def serve() -> None:
    from huggingface_hub import snapshot_download

    repo_dir = Path("/models/deliberate-v2-repo")
    os.environ.setdefault("HF_HOME", "/models/huggingface-home")
    snapshot_download(
        repo_id=MODEL_ID,
        revision=MODEL_REVISION,
        allow_patterns=[
            "chat_template.jinja",
            "config.json",
            "generation_config.json",
            "model-*.safetensors",
            "model.safetensors.index.json",
            "tokenizer.json",
            "tokenizer_config.json",
        ],
        local_dir=str(repo_dir),
    )
    index = json.loads((repo_dir / "model.safetensors.index.json").read_text(encoding="utf-8"))
    missing = sorted(name for name in set(index["weight_map"].values()) if not (repo_dir / name).is_file())
    if missing:
        raise RuntimeError(f"Model cache is missing checkpoint shards: {missing}")
    command = [
        "vllm", "serve", str(repo_dir),
        "--served-model-name", SERVED_MODEL,
        "--host", "0.0.0.0",
        "--port", str(VLLM_PORT),
        "--dtype", "auto",
        "--moe-backend", "triton",
        "--max-model-len", os.environ.get("MAX_MODEL_LEN", "16384"),
        "--gpu-memory-utilization", os.environ.get("GPU_MEM_UTIL", "0.85"),
        "--enable-auto-tool-choice",
        "--tool-parser-plugin", "/opt/gpt_oss_text_tool_parser.py",
        "--tool-call-parser", "gpt_oss_text",
        "--reasoning-parser-plugin", "/opt/gpt_oss_reasoning_parser.py",
        "--reasoning-parser", "openai_gptoss",
        "--chat-template", str(repo_dir / "chat_template.jinja"),
        "--enable-prefix-caching",
        "--enable-scale-out",
        "--api-key", os.environ["MODEL_API_KEY"],
    ]
    subprocess.Popen(command)
