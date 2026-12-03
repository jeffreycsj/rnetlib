#!/usr/bin/env bash
set -euo pipefail

project_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
architecture="$(uname -m)"
destination="${project_dir}/dist/linux-${architecture}"

cd "${project_dir}"
mkdir -p target
provenance_dir="$(mktemp -d "${project_dir}/target/package-source.XXXXXX")"
"${PYTHON:-python3}" -B scripts/check_crypto_dependencies.py
"${PYTHON:-python3}" -B scripts/package_evidence.py capture --output "${provenance_dir}/source.json"
# Reject stale SDK declarations before modifying the package destination. The check
# builds the release library and compares its Cargo-generated header to the SDK copy.
"${PYTHON:-python3}" -B scripts/generated_header.py --check --release
cargo build --locked -p rnet-game --bin game_soak --bin game_probe --release
"${DOTNET:-dotnet}" build csharp/RNet/RNet.csproj -c Release
case "${destination}" in
  "${project_dir}"/dist/linux-*) ;;
  *) echo "refusing to replace unexpected package path: ${destination}" >&2; exit 1 ;;
esac
rm -rf -- "${destination}"
mkdir -p "${destination}/include" "${destination}/lib" "${destination}/cpp" \
  "${destination}/go" "${destination}/proto" "${destination}/examples/cpp" "${destination}/examples/c" \
  "${destination}/bin" "${destination}/scripts"
mkdir -p "${destination}/cpp/rnet"
mkdir -p "${destination}/docs"
mkdir -p "${destination}/examples/go/game_quickstart"
mkdir -p "${destination}/examples/operations"
install -m 0644 examples/operations/*.json examples/operations/*.txt "${destination}/examples/operations/"
mkdir -p "${destination}/csharp/RNet" "${destination}/csharp/RNet.Smoke"
mkdir -p "${destination}/csharp/RNet.Quickstart"
install -m 0644 csharp/RNet/*.cs csharp/RNet/*.csproj "${destination}/csharp/RNet/"
install -m 0644 csharp/RNet.Smoke/*.cs csharp/RNet.Smoke/*.csproj "${destination}/csharp/RNet.Smoke/"
install -m 0644 csharp/RNet.Quickstart/*.cs csharp/RNet.Quickstart/*.csproj "${destination}/csharp/RNet.Quickstart/"
install -m 0644 csharp/RNet/bin/Release/net8.0/RNet.dll "${destination}/lib/RNet.dll"
install -m 0644 csharp/RNet/bin/Release/net8.0/RNet.xml "${destination}/lib/RNet.xml"
install -m 0644 target/release/librnet.a "${destination}/lib/librnet.a"
install -m 0755 target/release/librnet.so "${destination}/lib/librnet.so"
install -m 0755 target/release/game_soak "${destination}/bin/game_soak"
install -m 0755 target/release/game_probe "${destination}/bin/game_probe"
install -m 0755 scripts/run-game-soak.sh "${destination}/scripts/run-game-soak.sh"
install -m 0644 include/rnet.h "${destination}/include/rnet.h"
install -m 0644 cpp/rnet.hpp "${destination}/cpp/rnet.hpp"
install -m 0644 cpp/rnet/*.hpp "${destination}/cpp/rnet/"
cp -R go/rnet "${destination}/go/"
install -m 0644 examples/go/game_quickstart/*.go "${destination}/examples/go/game_quickstart/"
install -m 0644 proto/README.md "${destination}/proto/README.md"
install -m 0644 examples/c/game_echo.c examples/c/game_poll.h "${destination}/examples/c/"
install -m 0644 examples/cpp/echo_smoke.cpp "${destination}/examples/cpp/echo_smoke.cpp"
install -m 0644 examples/cpp/secure_echo_smoke.cpp "${destination}/examples/cpp/secure_echo_smoke.cpp"
install -m 0644 examples/cpp/game_echo_smoke.cpp "${destination}/examples/cpp/game_echo_smoke.cpp"
install -m 0644 examples/cpp/game_range_smoke.cpp "${destination}/examples/cpp/game_range_smoke.cpp"
install -m 0644 examples/cpp/game_quickstart.cpp examples/cpp/game_quickstart_support.hpp "${destination}/examples/cpp/"
install -m 0644 docs/adversarial-review.md "${destination}/docs/adversarial-review.md"
install -m 0644 docs/dependency-review.md "${destination}/docs/dependency-review.md"
install -m 0644 docs/game-production-qualification.md "${destination}/docs/game-production-qualification.md"
install -m 0644 docs/github-packages.md "${destination}/docs/github-packages.md"
install -m 0644 docs/getting-started.md "${destination}/docs/getting-started.md"
install -m 0644 docs/generated-c-header.md "${destination}/docs/generated-c-header.md"
install -m 0644 docs/release-evidence.md "${destination}/docs/release-evidence.md"
install -m 0644 docs/distributed-game-probe.md "${destination}/docs/distributed-game-probe.md"
install -m 0644 docs/game-operations.md docs/game-capacity-template.md "${destination}/docs/"
install -m 0644 docs/csharp.md docs/game-library-review.md "${destination}/docs/"
install -m 0644 docs/game-networking.md "${destination}/docs/game-networking.md"
install -m 0644 docs/production-deployment.md "${destination}/docs/production-deployment.md"
install -m 0644 docs/single-current-api.md "${destination}/docs/single-current-api.md"
install -m 0644 Cargo.lock LICENSE README.md SECURITY.md go.mod "${destination}/"
mkdir -p "${destination}/licenses/rnet-kcp"
install -m 0644 vendor/rnet-kcp/LICENSE vendor/rnet-kcp/UPSTREAM.md \
  vendor/rnet-kcp/upstream.Cargo.lock "${destination}/licenses/rnet-kcp/"

mkdir -p "${destination}/licenses/rnet-snow"
install -m 0644 vendor/rnet-snow/LICENSE-MIT vendor/rnet-snow/LICENSE-APACHE \
  vendor/rnet-snow/DALEK-LICENSE vendor/rnet-snow/UPSTREAM.md \
  vendor/rnet-snow/upstream.Cargo.lock vendor/rnet-snow/upstream-manifest.json \
  "${destination}/licenses/rnet-snow/"

"${PYTHON:-python3}" -B scripts/package_evidence.py seal \
  --before "${provenance_dir}/source.json" --package "${destination}"

(
  cd "${destination}"
  find . -type f ! -name SHA256SUMS -print0 | sort -z | xargs -0 sha256sum > SHA256SUMS
)
"${PYTHON:-python3}" -B scripts/package_evidence.py verify --package "${destination}"
# Preserve executable modes when workflow artifacts wrap the package in a ZIP.
tar -C "${project_dir}/dist" -czf "${destination}.tar.gz" "linux-${architecture}"
(
  cd "${project_dir}/dist"
  sha256sum "linux-${architecture}.tar.gz" > "linux-${architecture}.tar.gz.sha256"
)
