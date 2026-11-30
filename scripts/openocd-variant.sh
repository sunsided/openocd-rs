#!/bin/sh
# Install one OpenOCD variant for the live tests. CI uses it, and a developer can too.
#
#   sh scripts/openocd-variant.sh <master|esp32> <dir>
#
# Afterwards <dir>/bin/openocd is the binary to test, see `task test:live`. The pins below
# are the compatibility matrix of docs/compatibility.md. Change them together.
#
#   master: builds upstream OpenOCD from source with the dummy adapter and the jimtcl that
#           the commit bundles. Needs git, a C compiler, make, autoconf, automake, libtool,
#           pkg-config and texinfo.
#   esp32:  downloads the Linux x86-64 release of the Espressif fork and checks its SHA-256.
set -eu

# Upstream master, commit of 2026-11-26 ("doc: Mention RTT support on RISC-V targets").
MASTER_COMMIT=dc01652778db960b079c131c091ce9d4c98ce9ef
# Espressif fork, release of 2026-09-03. The hash is the line of the tarball in the
# release file openocd-esp32-v0.12.0-esp32-20260831-checksum.sha256.
ESP32_RELEASE=v0.12.0-esp32-20260831
ESP32_SHA256=89dcf8efc32296fa5c1f1cfb0268b82a2f14ce9b9cdcf76e817c51365aee6e5a

variant="$1"
mkdir -p "$2"
dir="$(cd "$2" && pwd)"

case "$variant" in
  master)
    src="$dir/src"
    # Without blobs, but with the history: the version text comes from `git describe`.
    git clone --quiet --filter=blob:none --no-checkout https://github.com/openocd-org/openocd.git "$src"
    git -C "$src" checkout --quiet "$MASTER_COMMIT"
    # The bundled jimtcl (0.84) on purpose: it hides commands with spaces from
    # `info commands`, which the capability probe must survive.
    git -C "$src" submodule --quiet update --init jimtcl
    (
      cd "$src"
      ./bootstrap nosubmodule
      ./configure --prefix="$dir" --enable-internal-jimtcl --enable-dummy \
        --disable-internal-libjaylink --disable-doxygen-html --disable-werror
      make -j"$(nproc)"
      make install
    )
    rm -rf "$src"
    ;;
  esp32)
    name="openocd-esp32-linux-amd64-${ESP32_RELEASE#v}.tar.gz"
    curl --silent --show-error --fail --location --output "$dir/$name" \
      "https://github.com/espressif/openocd-esp32/releases/download/$ESP32_RELEASE/$name"
    echo "$ESP32_SHA256  $dir/$name" | sha256sum --check -
    tar -xzf "$dir/$name" -C "$dir"
    rm "$dir/$name"
    # The fork ends OpenOCD when `init` finds no valid JTAG scan chain ("ESPRESSIF: Fail on
    # ID mismatch" in src/jtag/core.c). The dummy adapter has none, thus the wrapper
    # replaces the scan with nothing. `exec` keeps the process ID for the tests.
    mkdir -p "$dir/bin"
    cat > "$dir/bin/openocd" << EOF
#!/bin/sh
exec "$dir/openocd-esp32/bin/openocd" -c "proc jtag_init {} {}" "\$@"
EOF
    chmod +x "$dir/bin/openocd"
    ;;
  *)
    echo "unknown variant: $variant (expected master or esp32)" >&2
    exit 2
    ;;
esac

"$dir/bin/openocd" --version
