# Provider glue provenance

`aead.rs` (TLS 1.3 portion), `hash.rs`, and `hmac.rs` are adapted from the Rustls
project's `provider-example/src` at tag `v/0.23.35`, under the included MIT license:
https://github.com/rustls/rustls/tree/v/0.23.35/provider-example/src

SHA-256 of the original downloaded sources, before adaptation:

```
10135c794615e5bc878b63f660bf069309602180299ff6ee806b32f14418eaf6  aead.rs
c75f6ee4184a97b4371c0c1cb5cca2a4ced5e5bc74e84b4ced706f18c35fa1cc  hash.rs
5fd2c1709a9339021ecd8167d7a6d7f13ec22cbe310d809fd9b6adf5f5ae7cb4  hmac.rs
```

Adaptations remove TLS 1.2 and format the source. The other provider files are
local glue: caller entropy for both client random and X25519, low-order peer-key
rejection, no signing-key support, and P-256/SHA-256 plus P-384/SHA-384 DER signature verification. The
provider is deliberately finite and has not received a cryptographic audit.
Actual TLS protocol and chain/name/time verification are supplied by pinned
Rustls/webpki; cryptographic primitives are pinned RustCrypto dependencies.


P-384 support uses pinned RustCrypto `p384 = 0.13.1`, with defaults disabled and
`ecdsa` enabled. The crate depends on the existing elliptic-curve 0.13,
ecdsa 0.16, primeorder 0.13 and sha2 0.10 stack. Its primary source at commit
`409fd29e00f91cea6cb4f7b632326670e0162388`, `p384/src/ecdsa.rs`, explicitly selects
`sha2::Sha384` as NistP384's DigestPrimitive; verification calls the normal
`signature::Verifier` on a SEC1-decoded public key and DER-decoded signature.

Primary source:
https://github.com/RustCrypto/elliptic-curves/blob/409fd29e00f91cea6cb4f7b632326670e0162388/p384/src/ecdsa.rs

No custom certificate verifier or chain/name/time bypass is introduced. The
additional algorithm is registered in webpki's certificate algorithm list and
under `ECDSA_NISTP384_SHA384` for TLS CertificateVerify. TLS protocol version,
CHACHA20-POLY1305/SHA256 suite, X25519 and entropy provider remain unchanged.
Focused evidence is in `../../tests/evidence/p384/` (relative to this directory).
