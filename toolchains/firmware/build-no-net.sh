#!/usr/bin/env bash
# Run only on Spark2. SOURCE is a fresh orig + complete Debian series extraction.
set -euo pipefail
[[ $(hostname -s) == spark-a862 ]] || { echo 'Spark2 only' >&2; exit 1; }
firmware_source=$(realpath "${1:?patched source path}")
firmware_evidence=$(realpath "${2:?existing evidence directory}")
cd "$firmware_source"
[[ ! -d Build && ! -f Conf/target.txt ]] || { echo 'Requires fresh source' >&2; exit 1; }
cp OvmfPkg/OvmfPkgX64.fdf "$firmware_evidence/OvmfPkgX64.fdf.before"
python3 - "$firmware_evidence" <<'PY'
import hashlib,json,pathlib,sys
root=pathlib.Path('.')
evidence=pathlib.Path(sys.argv[1])
manifest={str(p):hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(root.rglob('*')) if p.is_file()}
encoded=(json.dumps(manifest,indent=2)+'\n').encode()
assert hashlib.sha256(encoded).hexdigest() == 'bf5fe2a8d9088b4e3b9e36ae40b2dc555d10bbc8080ad5a6c0d020f2f663e8ec', 'Wrong patched source baseline'
(evidence/'patched-source-before.json').write_bytes(encoded)
p=root/'OvmfPkg/OvmfPkgX64.fdf'
b=p.read_bytes(); line=b'  INF  OvmfPkg/VirtioNetDxe/VirtioNet.inf\r\n'
assert b.count(line)==1
p.write_bytes(b.replace(line,b''))
manifest[str(p)]=hashlib.sha256(p.read_bytes()).hexdigest()
(evidence/'patched-source-after.json').write_text(json.dumps(manifest,indent=2)+'\n')
PY
diff -u --label a/OvmfPkg/OvmfPkgX64.fdf --label b/OvmfPkg/OvmfPkgX64.fdf \
    "$firmware_evidence/OvmfPkgX64.fdf.before" OvmfPkg/OvmfPkgX64.fdf > "$firmware_evidence/omit-virtio-net.patch" || [[ $? == 1 ]]
export SOURCE_DATE_EPOCH=$(dpkg-parsechangelog -STimestamp)
firmware_version=$(dpkg-parsechangelog -SVersion)
firmware_date=$(date -u -d "@$SOURCE_DATE_EPOCH" +%m/%d/%Y)
export PYTHON3_ENABLE=TRUE
export GCC5_BIN=x86_64-linux-gnu-
export LC_ALL=C.UTF-8 TZ=UTC
unset WORKSPACE ECP_SOURCE EDK_SOURCE EFI_SOURCE EDK_TOOLS_PATH CONF_PATH MAKEFLAGS
{
    uname -a
    x86_64-linux-gnu-gcc --version
    x86_64-linux-gnu-ld --version
    gcc --version
    nasm -v
    iasl -v
    python3 --version
    make --version
    dpkg-query -W gcc-13-x86-64-linux-gnu binutils-x86-64-linux-gnu nasm acpica-tools uuid-dev python3
    printf 'SOURCE_DATE_EPOCH=%s\nVersion=%s\nReleaseDate=%s\n' "$SOURCE_DATE_EPOCH" "$firmware_version" "$firmware_date"
} > "$firmware_evidence/toolversions.txt"
set +u
set --
source edksetup.sh
set -u
# Native host utilities only; no ARM firmware target and no BaseTools test suite.
make -C BaseTools/Source/C -j8 > "$firmware_evidence/basetools.log" 2>&1
firmware_args=( -a X64 -t GCC5 -p OvmfPkg/OvmfPkgX64.dsc -b RELEASE -n 8
    -DCC_MEASUREMENT_ENABLE=TRUE -DNETWORK_HTTP_BOOT_ENABLE=TRUE
    -DNETWORK_IP6_ENABLE=TRUE -DNETWORK_TLS_ENABLE -DTPM2_ENABLE=TRUE -DFD_SIZE_4MB
    --pcd 'PcdFirmwareVendor=LUbuntu distribution of EDK II\0'
    --pcd "PcdFirmwareVersionString=L${firmware_version}\\0"
    --pcd "PcdFirmwareReleaseDateString=L${firmware_date}\\0" )
printf '%q ' build "${firmware_args[@]}" > "$firmware_evidence/build-command.txt"
printf '\n' >> "$firmware_evidence/build-command.txt"
build "${firmware_args[@]}" > "$firmware_evidence/build.log" 2>&1
mkdir "$firmware_evidence/artifacts"
cp Build/OvmfX64/RELEASE_GCC5/FV/OVMF_CODE.fd "$firmware_evidence/artifacts/OVMF_CODE_4M.no-net.fd"
cp Build/OvmfX64/RELEASE_GCC5/FV/OVMF_VARS.fd "$firmware_evidence/artifacts/OVMF_VARS_4M.no-net.fd"
sha256sum "$firmware_evidence"/artifacts/* > "$firmware_evidence/artifacts.sha256"
