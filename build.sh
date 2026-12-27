#!/usr/bin/env bash
set -euo pipefail
ROOT=/home/user/Doubao/chats/38457306144666114
SRC=$ROOT/lucky-block-mod
S=$ROOT/sdkfinal/sdk-tree/target/mod-build/standalone2/lucky_block
DELIVER=$ROOT/lucky_block.hmod
mkdir -p "$S/src"
rm -f "$S/src"/*.rs
cp "$SRC/src/"*.rs "$S/src/"
cp "$SRC/horizon-mod.toml" "$S/"
if [[ -f "$SRC/icon.png" ]]; then cp "$SRC/icon.png" "$S/icon.png"; fi
for d in assets data; do
  if [[ -d "$SRC/$d" ]]; then rm -rf "$S/$d"; mkdir -p "$S/$d"; cp -R "$SRC/$d/." "$S/$d/"; fi
done
sed -E 's#(horizon-mod-api = \{ path = ")[^"]*#\1../../../../crates/horizon-mod-api#' "$SRC/Cargo.toml" > "$S/Cargo.toml"
export PATH=/home/user/.rustup/toolchains/1.99.1-x86_64-unknown-linux-gnu/bin:$PATH
cd "$S"
"$ROOT/sdkfinal/sdk-tree/target/fast/cargo-horizon-mod" build --wasm
python3 "$SRC/tools/realign_std.py" "$S/target/horizon-mod/lucky_block.hmod" "$DELIVER"
cd "$ROOT/sdkfinal"
python3 tools/verify_mod.py "$DELIVER" --lock sdk-lock.json --std-dir std
mkdir -p "$SRC/target/horizon-mod"
cp "$DELIVER" "$SRC/target/horizon-mod/lucky_block.hmod"
BUILT_SHA=$(unzip -p "$DELIVER" horizon-mod.toml | grep -oE 'sha512 = "[0-9a-f]+"' | cut -d'"' -f2)
if [[ -n "$BUILT_SHA" ]]; then sed -i -E "s#sha512 = \"[0-9a-f]*\"#sha512 = \"$BUILT_SHA\"#" "$SRC/horizon-mod.toml"; fi
echo "ok: $DELIVER"
