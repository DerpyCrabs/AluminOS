# P-384/SHA-384 verification evidence

The real host-side Google diagnostic retained at `measured-google-chain.txt`
shows www.google.com leaf P-256/ECDSA-SHA256 issued by Google WE2 and a WE2
intermediate whose issuer is GTS Root R4, signed ECDSA-SHA384. This motivates
P-384 verification; it is not an AluminOS guest Google connection result. The
parent supplied the existing diagnostic file `/tmp/aluminos-google-chain.txt`.
No new external connection was performed by this task.

Production change: pin `p384 = 0.13.1`, defaults disabled, `ecdsa` enabled.
The verifier uses real RustCrypto SEC1 key parsing, DER ECDSA signature parsing
and SHA-384 verification, with ECDSA_P384/ECDSA_SHA384 algorithm IDs. It is added
to the existing WebPkiSupportedAlgorithms alongside P256, including TLS's
ECDSA_NISTP384_SHA384 mapping. Rustls/webpki still performs the actual path,
requested-name, time and trust-anchor checks. No verifier bypass was added;
TLS1.3, cipher suite, X25519 and caller entropy are unchanged. RSA remains outside
this finite scope. This custom provider has not received a cryptographic audit.

Primary RustCrypto release source was downloaded from crates.io on Spark1;
`p384-crate.sha256` equals its registry checksum
`fe42f1670a52a47d448f14b6a5c61dd78fce51856e68edaa38f7ae3a46b8d6b6`.
The crate's retained `.cargo_vcs_info.json` identifies commit
`409fd29e00f91cea6cb4f7b632326670e0162388`. Retained Cargo.toml.orig and
upstream-ecdsa.rs.txt document compatibility with existing RustCrypto
ecdsa0.16/elliptic-curve0.13/primeorder0.13/sha2 0.10. Its DigestPrimitive is
explicitly sha2::Sha384. [Primary source](https://github.com/RustCrypto/elliptic-curves/blob/409fd29e00f91cea6cb4f7b632326670e0162388/p384/src/ecdsa.rs).
No dependency upgrade to the newer RustCrypto generation was used.

Spark1 retained workspace `/home/crab/Projects/AluminOS-p384/source`:

```sh
cargo test -p aluminos-tls -j8
cargo check --locked -p aluminos-tls --lib --target aarch64-unknown-none -j8
```

One direct verification unit test and all 22 TLS integration tests pass. The new
independent ring/rcgen certificate fixtures cover a P384 root signing a P256
intermediate/leaf chain, a P384 leaf TLS CertificateVerify, a mutated intermediate
signature rejected with BadSignature, and wrong-name/time/untrusted-root rejection.
The direct verifier additionally rejects altered message/signature, malformed
key, raw instead of DER signature and appended DER bytes. These are synthetic
cryptographic peer/certificate fixtures, not host or guest Google acceptance.
The existing P256 protocol/entropy/fragmentation checks remain passing.
No local build/test. ARM no_std library check passes. Logs and exact tool/source
identities are retained. Formatting afterward did not change semantics.

`cargo-lock-add-p384.patch` is a **minimal parent merge patch**, not an applied
local Cargo.lock change. It adds one dependency to aluminos-tls and one p384
package stanza. `lock-delta.json` confirms no transitive package version changes.
The remote minimal workspace prunes unrelated workspace packages, so its whole
Cargo.lock must not replace the parent lock. The patch deliberately preserves
all unrelated parent packages. Parent owns applying that patch, full integration
and the actual DNS/TCP/TLS Google guest run.
