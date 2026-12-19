#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
rm -rf build lambda_deployment.zip
mkdir -p build
python3 -m pip install --upgrade --target build -r requirements.txt
cp lambda_function.py build/
(cd build && zip -qr ../lambda_deployment.zip .)
echo "Creat: $(pwd)/lambda_deployment.zip"
