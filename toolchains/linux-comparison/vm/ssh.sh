#!/bin/sh
# Execute on Spark3. The private key remains solely in the isolated remote tree.
set -eu
root=/home/crab/Projects/AluminOS-linux-comparison
exec ssh -i "$root/private/id_ed25519" -p 2233 -o BatchMode=yes -o IdentitiesOnly=yes \
  -o StrictHostKeyChecking=accept-new -o UserKnownHostsFile="$root/private/known_hosts" \
  -o ConnectTimeout=5 aluminos@127.0.0.1 "$@"
