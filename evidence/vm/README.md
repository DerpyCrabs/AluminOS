# ARM Linux VM setup evidence

Actual guest boot/SSH/cloud-init completion verified on Spark3. See
`toolchains/linux-comparison/vm/README.md` for topology, exact pins and remote
access. Image/metadata authenticated against the installed Ubuntu cloudimage
keyring; no private SSH key is included. VM remains available to parent work.

* signature.log + SHA256SUMS(.gpg): signed official dated-image proof.
* provenance.json/base-info.json: authenticated image/artifact/keyring hashes.
* command.json/qemu-ldd.txt/qmp-verification.json: exact launch and actual KVM,
  CPU, memory, PCI device proof.
* guest-verification.log: actual Linux/OS/cloud-init/disk/SSH service.
* guest-root-and-clock.log: actual sudo root identity/date (the attempted
  formatted package listing produced blank lines; corrected full listing is
  independently retained in guest-packages.log).
* host-packages.txt/host-tools.sha256.json/guest-packages.log: package/tool state.
* access-scope.log/qmp-scope-and-manifest.log: loopback-only SSH, private key/base/
  QMP permissions and signed manifest checksum.
* preparation-first-download-interrupted.log: preserved initial slow-download
  interruption; preparation.log records verified resumed success.

No browser/GUI install, Ladybird build, benchmark or comparison outcome is claimed.
