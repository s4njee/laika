# Sourced by the scripts that build the app for a page. SQLite, which the page reads a
# Photos library's database with, is C: it needs a clang that can make WebAssembly, which
# Apple's can't and LLVM's own (`brew install llvm`) can.
if [ -z "${CC_wasm32_unknown_unknown:-}" ]; then
    for llvm in /opt/homebrew/opt/llvm/bin /usr/local/opt/llvm/bin; do
        if [ -x "$llvm/clang" ]; then
            export CC_wasm32_unknown_unknown="$llvm/clang"
            export AR_wasm32_unknown_unknown="$llvm/llvm-ar"
            break
        fi
    done
fi
if [ -z "${CC_wasm32_unknown_unknown:-}" ]; then
    echo "No clang that targets WebAssembly was found. Install one (brew install llvm) or set CC_wasm32_unknown_unknown." >&2
    exit 1
fi
