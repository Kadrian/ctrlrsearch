#!/bin/bash

# Releases the version in Cargo.toml: macOS binary (Apple Silicon) -> GitHub
# release -> Homebrew formula in the tap. `--dry-run` stops before anything
# is pushed.

set -euo pipefail
cd "$(dirname "$0")/.."

repo=Kadrian/ctrlrsearch
tap=Kadrian/homebrew-tap
target=aarch64-apple-darwin
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
tag="v$version"
tarball="ctrlrsearch-$version-macos-arm64.tar.gz"
out=$(mktemp -d)
dry_run=${1:-}

if [ "$dry_run" != "--dry-run" ]; then
  [ -z "$(git status --porcelain)" ] || { echo "commit your changes first" >&2; exit 1; }
  if git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
    echo "$tag exists already, bump the version in Cargo.toml" >&2
    exit 1
  fi
fi

cargo test --locked
# The remap keeps the home directory, and with it the user name, out of the
# paths rustc bakes into the binary.
CARGO_TARGET_DIR=target RUSTFLAGS="--remap-path-prefix=$HOME=~" \
  cargo build --release --locked --target "$target"
cp "target/$target/release/ctrlrsearch" LICENSE "$out/"
tar -czf "$out/$tarball" -C "$out" ctrlrsearch LICENSE

cat > "$out/ctrlrsearch.rb" <<FORMULA
class Ctrlrsearch < Formula
  desc "Shell history for zsh, for Ctrl-R and arrow-up: one local SQLite file"
  homepage "https://github.com/$repo"
  url "https://github.com/$repo/releases/download/$tag/$tarball"
  version "$version"
  sha256 "$(shasum -a 256 "$out/$tarball" | cut -d' ' -f1)"
  license "MIT"

  depends_on arch: :arm64
  depends_on :macos

  def install
    bin.install "ctrlrsearch"
  end

  def caveats
    <<~EOS
      Add this to ~/.zshrc, after anything else that binds arrow-up or Ctrl-R:
        eval "\$(ctrlrsearch init zsh)"
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/ctrlrsearch --version")
    assert_match "ctrlrsearch-search", shell_output("#{bin}/ctrlrsearch init zsh")
  end
end
FORMULA

if [ "$dry_run" = "--dry-run" ]; then
  echo "dry run, nothing pushed: $out/$tarball, $out/ctrlrsearch.rb"
  exit 0
fi

git tag "$tag"
git push origin HEAD "$tag"
gh release create "$tag" "$out/$tarball" --repo "$repo" --title "$tag" --generate-notes

gh repo clone "$tap" "$out/tap" -- --depth 1
mkdir -p "$out/tap/Formula"
cp "$out/ctrlrsearch.rb" "$out/tap/Formula/"
git -C "$out/tap" add Formula/ctrlrsearch.rb
git -C "$out/tap" commit -m "ctrlrsearch $version"
git -C "$out/tap" push

echo "released $tag: brew install kadrian/tap/ctrlrsearch"
