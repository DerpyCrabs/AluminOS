#!/bin/sh
# Run inside the isolated Linux VM after apt completes; no host system changes.
set -eu
[ "$(id -un)" = aluminos ]
root=/home/aluminos/linux-comparison
mkdir -p "$root/runtime"
# The exact native font bytes and aliases; only the filesystem ABI differs.
printf '%s  %s\n' 113fa361647b353fddf55648e16510b2cadc6208c7e02634278efe2299edf7ed "$root/runtime/resources.tar" | sha256sum -c -
sudo tar -xf "$root/runtime/resources.tar" -C / --wildcards "res/fonts/*" res/fonts.conf
sudo install -m 0644 "$root/runtime/ca.pem" /usr/local/share/ca-certificates/aluminos-comparison.crt
sudo update-ca-certificates
if ! grep -q '^10.0.2.2 aluminos.test$' /etc/hosts; then
 printf '\n10.0.2.2 aluminos.test\n' | sudo tee -a /etc/hosts >/dev/null
fi
# Preserve the exact origin and real TLS while matching AluminOS's host fixture route.
sudo iptables -t nat -C OUTPUT -d 10.0.2.2 -p tcp --dport 443 -j DNAT --to-destination 10.0.2.2:8443 2>/dev/null ||
 sudo iptables -t nat -A OUTPUT -d 10.0.2.2 -p tcp --dport 443 -j DNAT --to-destination 10.0.2.2:8443
curl --fail --silent --show-error https://aluminos.test/speedometer/ -o "$root/runtime/served-index.html"
sha256sum "$root/runtime/served-index.html"
sudo iptables-save > "$root/runtime/iptables.txt"
