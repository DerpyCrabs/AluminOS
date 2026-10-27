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
rejection, no signing-key support, and P-256 DER signature verification. The
provider is deliberately finite and has not received a cryptographic audit.
Actual TLS protocol and chain/name/time verification are supplied by pinned
Rustls/webpki; cryptographic primitives are pinned RustCrypto dependencies.
