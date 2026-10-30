# Finite TLS trust anchor

`gts-root-r4.der` is the official self-signed Google Trust Services GTS Root R4
certificate, retained for the parent's explicit boot-root configuration. It is a
trust anchor, not a pinned Google leaf or intermediate. No filesystem API or
implicit global trust store is introduced; parent embeds these immutable bytes
and supplies them through the existing TLS Config trusted_roots API.

Official source: [Google certificate](https://pki.goog/repo/certs/gtsr4.pem),
[Google Trust Services repository](https://pki.goog/repository/).
Fetched on Spark3 over verified HTTPS with redirect protocols restricted to HTTPS.
Raw response headers, acquisition timestamp and OpenSSL inspection are retained
under `evidence/gts-root-r4/`. Remote acquisition remains at
`spark-3:/home/crab/Projects/AluminOS-gts-root-r4/`.

DER: 525 bytes; SHA256
`349dfa4058c5e263123b398ae795573c4e1313c83fe68f93556cd5e8031b3c7d`.
The exact PEM source is also retained; its SHA256 is
`7e8b80d078d3dd77d3ed2108dd2b33412c12d7d72cb0965741c70708691776a2`.
All pins and certificate metadata are recorded in `gts-root-r4.lock.json`.

Subject and issuer are both `C=US, O=Google Trust Services LLC, CN=GTS Root R4`.
Public key: NIST P-384 / secp384r1, 384 bits. Self-signature: ECDSA with SHA-384,
verified using `openssl verify -check_ss_sig -CAfile gtsr4.pem gtsr4.pem`.
Validity: 2016-06-22 00:00:00 UTC through 2036-06-22 00:00:00 UTC.
The downloaded PEM and converted DER exactly match installed Ubuntu/Mozilla
`/usr/share/ca-certificates/mozilla/GTS_Root_R4.crt`, from
`ca-certificates 20260601~24.04.1`; the comparison used `cmp` on DER and matching
PEM hashes. Self-signature verification alone is not the source of trust: the
official HTTPS acquisition and independent installed trust-store match establish
the retained artifact's provenance.

The measured Google WE2 intermediate has a P-256 key and an ECDSA-SHA384
signature by this root's P-384 key. The server's observed chain also contains a
GlobalSign cross-signed R4 certificate with an RSA signature; this retained
artifact is the official self-signed R4 trust anchor, allowing path termination
at R4 without trusting that cross-signature. Rustls/webpki still validates the
leaf/intermediate signatures, original requested hostname and actual current
time. This does not authorize any certificate/name/time bypass or an arbitrary
public-site compatibility claim. No guest or public HTTPS success is claimed by
this artifact acquisition.

## Public browser trust store

Ordinary browser images now route every valid HTTPS DNS origin through DNS,
using its requested port, SNI name and HTTP authority. This does not depend on
`test-browser-google`; that feature selects a diagnostic workload only. The
exact `https://aluminos.test` authority retains its private fixture mapping and
root, which are never supplied to public origins.

`public-roots.bin` contains the 118 roots in curl's Mozilla snapshot dated
2026-10-20, acquired over verified HTTPS from
[CA Extract](https://curl.se/docs/caextract.html). Its source and output SHA256
pins are in `public-roots.lock.json`. The certificate data is MPL-2.0; see
`LICENSE-MPL-2.0`. The binary format is repeated little-endian u32 lengths and
DER certificates. It is a reviewed runtime resource, not captured run output.

Update by downloading `https://curl.se/ca/cacert.pem` with verified HTTPS to an
ignored or external archive, reviewing the Mozilla changes, then running
`python3 resources/tls/update-public-roots.py ARCHIVED_PEM` and updating the
expected store count in the TLS regression. `--check` reproduces the pinned
binary and lock from that PEM. The original input is retained under
`target/public-browsing/cacert.pem` on the developer workstation and in the
Spark-2 public-browsing archive. Runtime decoding rejects truncation, empty
certificates, more than 256 roots and certificates above the existing TLS input
limit. The TLS tests parse every embedded root with rustls.
