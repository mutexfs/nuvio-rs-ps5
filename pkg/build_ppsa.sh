#!/usr/bin/env bash
set -euo pipefail
exec > /work/pkg/build_ppsa.log 2>&1

export DEBIAN_FRONTEND=noninteractive
if ! dpkg -s zlib1g-dev >/dev/null 2>&1; then
  apt-get update -qq
  apt-get install -y -qq --no-install-recommends zlib1g-dev >/dev/null
fi

NATIVE=/work/pkg/evo-ref/native-app
EVOREF=/work/pkg/evo-ref
BUILD=/tmp/ppsa-build
APPDIR=/work/pkg/PPSA98787
PS5_SYSROOT=/opt/ps5sdk/target
STUBDIR="${PS5_SYSROOT}/lib"
MODULE_SDK=0x02000009
COMPANION_SDK=0x08050001
FSELF_MAGIC=0x1D3D154F

rm -rf "${BUILD}"
mkdir -p "${BUILD}/host" "${BUILD}/obj" "${BUILD}/shim" "${BUILD}/stubs" "${APPDIR}/sce_module"

echo "=== 1. Build host converter (ps5-native-tool) ==="
clang++-18 -std=c++20 -O2 -Wall -Wextra \
  "${NATIVE}/native_app_builder.cpp" \
  "${NATIVE}/self_container.cpp" \
  "${NATIVE}/elf_object.cpp" \
  "${NATIVE}/sce_module_writer.cpp" \
  -lz -o "${BUILD}/host/ps5-native-tool"

echo "=== 2. Build clean-room sce_module/libc.prx ==="
clang++-18 -std=c++20 -O2 -Wall -Wextra \
  "${NATIVE}/libc_builder.cpp" -o "${BUILD}/shim/libc-builder"
"${BUILD}/shim/libc-builder" "${NATIVE}/runtime/api-surface.txt" \
  "${NATIVE}/runtime/imports.txt" "${BUILD}/shim/libc.raw.elf"
"${BUILD}/host/ps5-native-tool" self --sign \
  --in "${BUILD}/shim/libc.raw.elf" \
  --out "${APPDIR}/sce_module/libc.prx" >/dev/null
sha256sum "${APPDIR}/sce_module/libc.prx"
cat "${NATIVE}/runtime/libc.prx.sha256"

echo "=== 3. Build nuvio-rs staticlib ==="
cd /work
cargo build --release --lib \
  --target /work/x86_64-sie-ps5.json \
  -Z build-std=core,alloc \
  -Z build-std-features=compiler-builtins-mem \
  -Z json-target-spec
LIB_RS="/work/target/x86_64-sie-ps5/release/libnuvio_rs.a"
ls -la "${LIB_RS}"

echo "=== 4. Compile app CRT + malloc_shim + EVO HW engine + nuvio_engine ==="
FF_INC=/opt/ps5ffmpeg/include
FF_LIB=/opt/ps5ffmpeg/lib
TFLAGS=(
  --target=x86_64-sie-ps5 -fPIC -femulated-tls -fno-plt -fno-stack-protector
  -O2 -ffunction-sections -fdata-sections
  -DEVO_APP_MODULE=1 -DEVO_TARGET_PS5=1 -DEVO_AGC_DEVICE=1 -DEVO_AGC_HAVE_VIDEO_PIPES=1
  -DEVO_VDEC_NATIVE_SECONDARY=1 -DEVO_VDEC_NATIVE_SECONDARY_4K=1 -DEVO_VDEC_NATIVE_10BIT=1
  -isystem "${PS5_SYSROOT}/include"
  -I"${FF_INC}"
  -I"${EVOREF}/media/include"
  -I"${EVOREF}/include"
  -I"${EVOREF}/pp/include"
  -I"${EVOREF}/shaders/agc"
  -I"${EVOREF}"
)

clang-18 "${TFLAGS[@]}" -std=c11 -c "${NATIVE}/stubs/malloc_shim.c" -o "${BUILD}/obj/malloc_shim.o"
clang-18 "${TFLAGS[@]}" -std=c11 -c /work/pkg/app_crt_c.c -o "${BUILD}/obj/app_crt.o"
clang-18 "${TFLAGS[@]}" -std=c11 -c /work/pkg/evo_shims.c -o "${BUILD}/obj/evo_shims.o"
clang-18 "${TFLAGS[@]}" -std=c11 -c /work/pkg/nuvio_engine.c -o "${BUILD}/obj/nuvio_engine.o"
clang-18 "${TFLAGS[@]}" -std=c11 -Wall -c /work/pkg/nuvio_ui_gpu.c -o "${BUILD}/obj/nuvio_ui_gpu.o"
clang-18 "${TFLAGS[@]}" -std=c11 -Wall -c /work/pkg/bs_packer.c -o "${BUILD}/obj/bs_packer.o"
clang-18 "${TFLAGS[@]}" -std=c11 -fno-strict-aliasing -I/work/pkg -c /work/pkg/nuvio_font.c -o "${BUILD}/obj/nuvio_font.o"
clang-18 "${TFLAGS[@]}" -std=c11 -fno-strict-aliasing -I/work/pkg -c /work/pkg/nuvio_image.c -o "${BUILD}/obj/nuvio_image.o"
clang-18 "${TFLAGS[@]}" -std=c11 -Wall -c /work/pkg/nuvio_sfx.c -o "${BUILD}/obj/nuvio_sfx.o"
WEBP=/work/pkg/third_party/libwebp
WEBP_OBJS=()
for src in "${WEBP}"/src/dec/*.c "${WEBP}"/src/dsp/*.c "${WEBP}"/src/utils/*.c; do
  obj="${BUILD}/obj/webp_$(basename "${src}" .c).o"
  clang-18 "${TFLAGS[@]}" -std=gnu11 -I"${WEBP}" -c "${src}" -o "${obj}"
  WEBP_OBJS+=("${obj}")
done

EVO_SRCS=(
  "${EVOREF}/media/src/evo_agc_runtime.c"
  "${EVOREF}/media/src/evo_agc_shader_header.c"
  "${EVOREF}/media/src/evo_agc_transient_ring.c"
  "${EVOREF}/media/src/evo_agc_writer.c"
  "${EVOREF}/media/src/evo_direct_mem.c"
  "${EVOREF}/media/src/evo_hw.c"
  "${EVOREF}/media/src/evo_dovi.c"
  "${EVOREF}/media/src/evo_vdec_native.c"
  "${EVOREF}/media/src/evo_vdec_ffmpeg.c"
)
EVO_OBJS=()
for src in "${EVO_SRCS[@]}"; do
  base="$(basename "${src}" .c)"
  obj="${BUILD}/obj/${base}.o"
  echo "  compiling ${base}.c"
  clang-18 "${TFLAGS[@]}" -std=gnu11 -c "${src}" -o "${obj}"
  EVO_OBJS+=("${obj}")
done

echo "=== 5. Harvest exact PRX stub imports (libSceAgc, libSceAgcDriver, libSceVideodec2) ==="
UNDEF="${BUILD}/obj-undef.txt"
: > "${UNDEF}"
for o in "${BUILD}"/obj/*.o "${LIB_RS}"; do
  llvm-nm-18 -u "${o}" 2>/dev/null | grep -oE '\bsce(Agc|Videodec2)[A-Za-z0-9_]*' >> "${UNDEF}" || true
done
sort -u -o "${UNDEF}" "${UNDEF}"

PRX_STUBS=()
for lib in libSceAgc libSceAgcDriver libSceVideodec2; do
  csrc="${BUILD}/stubs/${lib}.c"
  so="${BUILD}/stubs/${lib}.so"
  : > "${csrc}"
  if [[ "${lib}" == "libSceAgc" ]]; then
    grep -E '^sceAgc' "${UNDEF}" | grep -v '^sceAgcDriver' | awk '{print "void " $1 "(void){}"}' > "${csrc}" || true
  elif [[ "${lib}" == "libSceAgcDriver" ]]; then
    grep -E '^sceAgcDriver' "${UNDEF}" | awk '{print "void " $1 "(void){}"}' > "${csrc}" || true
  else
    grep -E '^sceVideodec2' "${UNDEF}" | awk '{print "void " $1 "(void){}"}' > "${csrc}" || true
  fi
  cnt="$(wc -l < "${csrc}")"
  echo "  ${lib}.sprx -> ${cnt} syms"
  if (( cnt > 0 )); then
    /opt/ps5sdk/bin/prospero-clang -shared -nostdlib -nodefaultlibs -fPIC \
      -Wl,-soname,"${lib}.sprx" -o "${so}" "${csrc}"
    PRX_STUBS+=("${so}")
  fi
done

echo "=== 6. Link llvm-pie.elf (LC_ALL=C so libkernel.so < libkernel_web.so) ==="
export LC_ALL=C
DAV1D_ARG=()
if [[ -f "${FF_LIB}/libdav1d.a" ]]; then
  DAV1D_ARG=("${FF_LIB}/libdav1d.a")
fi
STUB_ARGS=()
for s in "${PRX_STUBS[@]}"; do STUB_ARGS+=(--stub "${s}"); done

/opt/ps5sdk/bin/prospero-lld -T "${NATIVE}/ps5-pie.ld" --eh-frame-hdr \
  --version-script "${NATIVE}/app-symbols.map" \
  --exclude-libs=ALL --error-limit=0 \
  -e _start -o "${BUILD}/llvm-pie.elf" \
  "${BUILD}/obj/malloc_shim.o" \
  "${BUILD}/obj/app_crt.o" \
  "${BUILD}/obj/evo_shims.o" \
  "${BUILD}/obj/nuvio_font.o" \
  "${BUILD}/obj/nuvio_image.o" \
  "${BUILD}/obj/nuvio_sfx.o" \
  "${WEBP_OBJS[@]}" \
  "${BUILD}/obj/nuvio_engine.o" \
  "${BUILD}/obj/nuvio_ui_gpu.o" \
  "${BUILD}/obj/bs_packer.o" \
  "${EVO_OBJS[@]}" \
  --whole-archive "${LIB_RS}" --no-whole-archive \
  "${PRX_STUBS[@]}" \
  --start-group \
    "${FF_LIB}/libavformat.a" \
    "${FF_LIB}/libavcodec.a" \
    "${FF_LIB}/libswscale.a" \
    "${FF_LIB}/libswresample.a" \
    "${FF_LIB}/libavutil.a" \
    "${FF_LIB}/libz.a" \
    "${DAV1D_ARG[@]}" \
  --end-group \
  --as-needed "${STUBDIR}"/*.so \
  "${PRX_STUBS[@]}" \
  --start-group "${STUBDIR}/libc.a" --end-group

echo "=== 7. Convert LLVM PIE -> PS5 module -> verify 64KB RO_OFFSET -> sign FSELF ==="
"${BUILD}/host/ps5-native-tool" link \
  --in "${BUILD}/llvm-pie.elf" \
  --out "${BUILD}/eboot.elf" \
  --stub-dir "${STUBDIR}" \
  "${STUB_ARGS[@]}" \
  --module-sdk "${MODULE_SDK}" \
  --companion-sdk "${COMPANION_SDK}" \
  --file-name eboot.elf

RO_OFFSET="$(llvm-readelf-18 -lW "${BUILD}/eboot.elf" | awk '$1=="LOAD" && $7=="R" && $8 ~ /^0x/ {print $2; exit}')"
echo "RO_OFFSET=${RO_OFFSET}"
if [[ -n "${RO_OFFSET}" ]] && (( (RO_OFFSET & 0xFFFF) != 0 )); then
  echo "ERROR: RO_OFFSET ${RO_OFFSET} is not a multiple of 64 KB!"
  exit 1
fi

"${BUILD}/host/ps5-native-tool" self --sign \
  --in "${BUILD}/eboot.elf" \
  --out "${APPDIR}/eboot.bin" \
  --magic "${FSELF_MAGIC}"

"${BUILD}/host/ps5-native-tool" self --inspect --file "${APPDIR}/eboot.bin"
ls -la "${APPDIR}/eboot.bin" "${APPDIR}/sce_module/libc.prx"
sha256sum "${APPDIR}/eboot.bin"
echo "=== PPSA BUILD DONE ==="
