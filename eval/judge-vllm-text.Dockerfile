# syntax=docker/dockerfile:1
# Text-only certified-judge serving image. The upstream vLLM image is the
# immutable base; this derived image removes optional multimodal/KV-connector
# runtime packages that are outside the text-judge serving path, then applies
# fixed OS/Python dependency versions. Do not retag it as a general-purpose
# multimodal vLLM image.
FROM docker.io/vllm/vllm-openai@sha256:2bc6605febd23ee04e059289f098f85346c403fb43c674df16279ed1aeb7d9ff

SHELL ["/bin/bash", "-euo", "pipefail", "-c"]

RUN apt-get update \
    && apt-get install -y --no-install-recommends --only-upgrade \
        apt=2.8.4ubuntu0.1 libapt-pkg6.0t64=2.8.4ubuntu0.1 \
        openssl=3.0.13-0ubuntu3.18 libssl3t64=3.0.13-0ubuntu3.18 \
    && apt-get remove -y \
        ffmpeg python3-cryptography python3-httplib2 python3-jwt python3-oauthlib \
    && apt-get autoremove -y \
    && ln -sf /etc/alternatives/python3 /usr/bin/python3 \
    && ln -sf /usr/bin/python3 /usr/local/bin/python \
    && rm -rf /var/lib/apt/lists/*

RUN uv pip uninstall --system \
        opencv-python-headless torchcodec PyNvVideoCodec mooncake-transfer-engine-cuda13 \
    && uv pip install --system urllib3==2.8.0 filelock==4.3.0 setuptools==84.1.0 \
    && /usr/bin/python3.14 -c "import importlib.metadata, importlib.util; assert all(importlib.util.find_spec(m) is None for m in ('cv2', 'torchcodec', 'PyNvVideoCodec', 'mooncake')); assert importlib.metadata.version('urllib3') == '2.8.0'; assert importlib.metadata.version('filelock') == '4.3.0'; assert importlib.metadata.version('setuptools') == '84.1.0'; import vllm; assert vllm.__version__ == '0.35.0', vllm.__version__" \
    && python --version \
    && VLLM_TARGET_DEVICE=cpu vllm --version \
    && rm -f /usr/local/bin/uv /usr/local/bin/uvx
