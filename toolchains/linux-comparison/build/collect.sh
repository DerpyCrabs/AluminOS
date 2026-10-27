#!/bin/sh
# Run on Spark3 only. Private key remains in parent's isolated remote tree.
set -eu
base=/home/crab/Projects/AluminOS-linux-comparison
out=$base/build-staging/evidence-vm
mkdir -p "$out/logs" "$out/config"
transport="ssh -i $base/private/id_ed25519 -p 2233 -o BatchMode=yes -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile=$base/private/known_hosts"
rsync -a -e "$transport" aluminos@127.0.0.1:/home/aluminos/linux-comparison/logs/ "$out/logs/"
rsync -a -e "$transport" aluminos@127.0.0.1:/home/aluminos/linux-comparison/build/CMakeCache.txt aluminos@127.0.0.1:/home/aluminos/linux-comparison/build/compile_commands.json aluminos@127.0.0.1:/home/aluminos/linux-comparison/build/vcpkg-manifest-install.log "$out/config/"
rsync -a -e "$transport" aluminos@127.0.0.1:/home/aluminos/linux-comparison/build/CMakeFiles/3.30.5/CMakeSystem.cmake aluminos@127.0.0.1:/home/aluminos/linux-comparison/build/vcpkg_installed/vcpkg/status "$out/config/"
