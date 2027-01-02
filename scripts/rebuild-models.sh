#!/bin/sh
# Usage: scripts/rebuild-models.sh [folder]. Needs git, curl, uv and 4 GB of disk.
set -eu
mkdir -p "${1:-rebuilt-models}"
cd "${1:-rebuilt-models}"

fetch() {
    [ -f "$1" ] || curl -fL --retry 3 -o "$1" "$2"
    echo "$3  $1" | sha256sum -c
}
fetch kim.ckpt https://huggingface.co/KimberleyJSN/melbandroformer/resolve/ac9b0614ab3cd7f77219e18ba494dfd93956c348/MelBandRoformer.ckpt 87201f4d31afb5bc79993230fc49446918425574db48c01c405e44f365c7559e
# The author's repo has no settings file. This one comes from python-audio-separator.
fetch kim.yaml https://github.com/nomadkaraoke/python-audio-separator/releases/download/model-configs/vocals_mel_band_roformer.yaml b958b29c8f7195f0d86bee6759a33980db675c4ecaf2fcaa80fa125828e6cd38
fetch karaoke.ckpt https://huggingface.co/anvuew/karaoke_bs_roformer/resolve/0d4423d42e12cf2ba39ae09171028507b8a2a7be/karaoke_bs_roformer_anvuew.ckpt 206d04757cb5f75ca3b55f8a0a48f5c26aa2351d4ff3c7adbfc9affa30ea3ae4
fetch karaoke.yaml https://huggingface.co/anvuew/karaoke_bs_roformer/resolve/0d4423d42e12cf2ba39ae09171028507b8a2a7be/karaoke_bs_roformer_anvuew.yaml 5cb3f127ecbc6a8e37f31ea7e05f60f360a44da43e857bde805b7b68558f6338

[ -d converter ] || git clone -q https://github.com/chenmozhijin/BSRoformer.cpp converter
git -C converter checkout -q a7b9625f0f4146cacf3c46080d1139833cd4d4c2

uv venv -q --clear --python 3.13 python
uv pip install -q --python python --torch-backend cpu torch==2.16.0 gguf==0.19.0 pyyaml==6.0.5 librosa==1.1.0 einops==0.8.2 numpy==2.5.5

for name in kim karaoke; do
    python/bin/python converter/scripts/convert_to_gguf.py --ckpt $name.ckpt --config $name.yaml --out $name-fp16.gguf --dtype fp16 > /dev/null
done

# The same checksums as in src/models.rs, which the app checks after each download.
sha256sum -c <<SUMS
2a1cb9fc23f999151e87e4d9af7cee18bffae5556e134f5df7d26ffbdf83e6a0  kim-fp16.gguf
31b3c33e570ba5a2d0692202914f873d78cb0aec9252012df2b82a1bd3c14c11  karaoke-fp16.gguf
SUMS
