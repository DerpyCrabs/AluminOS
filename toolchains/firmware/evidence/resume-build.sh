#!/bin/bash
set -eo pipefail
firmware_evidence=/home/crab/Projects/AluminOS-runs/ovmf-no-net-0044/evidence
cd /home/crab/Projects/AluminOS-runs/ovmf-no-net-0044/source
export PYTHON3_ENABLE=TRUE GCC5_BIN=x86_64-linux-gnu- LC_ALL=C.UTF-8 TZ=UTC SOURCE_DATE_EPOCH=1790178028
firmware_version=2024.02-2ubuntu0.10
firmware_date=09/23/2026
source edksetup.sh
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
