These are test-only RSA-2048 key/signature fixtures, consumed by the provider
unit tests and in-memory rustls handshake tests. Never use the private key as a
network identity. `rsa-public.der` is the PKCS#1 public key corresponding to
`rsa-2048.pk8` (PKCS#8 private key). OpenSSL produced the six signatures over
`rsa-message.txt`, using SHA-256/384/512 and PKCS#1 v1.5 or PSS with a salt
exactly the digest length. Tests also change the message/signature, truncate
DER/signatures and substitute every other hash/padding combination.

To regenerate, convert the private key to PEM in an ignored directory with
`openssl pkey -inform DER -in rsa-2048.pk8 -out PRIVATE.pem`. For each SHA hash,
use `openssl dgst -sha256 -sign PRIVATE.pem -out rsa-pkcs1-sha256.sig rsa-message.txt`,
or add `-sigopt rsa_padding_mode:pss -sigopt rsa_pss_saltlen:digest` for PSS.
Use `openssl rsa -in PRIVATE.pem -RSAPublicKey_out -outform DER -out rsa-public.der`
for the public key. PSS regeneration produces a different valid randomized
signature; a fixture update therefore needs the normal review and tests.
