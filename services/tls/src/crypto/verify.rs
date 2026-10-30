use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier};
use rustls::{
    SignatureScheme,
    crypto::WebPkiSupportedAlgorithms,
    pki_types::{AlgorithmIdentifier, InvalidSignature, SignatureVerificationAlgorithm, alg_id},
};
pub(super) static ALGORITHMS: WebPkiSupportedAlgorithms = WebPkiSupportedAlgorithms {
    all: &[&P256, &P384, &RSA_SHA256, &RSA_SHA384, &RSA_SHA512, &RSA_PSS256, &RSA_PSS384, &RSA_PSS512],
    mapping: &[
        (SignatureScheme::RSA_PSS_SHA256, &[&RSA_PSS256]),
        (SignatureScheme::RSA_PSS_SHA384, &[&RSA_PSS384]),
        (SignatureScheme::RSA_PSS_SHA512, &[&RSA_PSS512]),
        (SignatureScheme::RSA_PKCS1_SHA256, &[&RSA_SHA256]),
        (SignatureScheme::RSA_PKCS1_SHA384, &[&RSA_SHA384]),
        (SignatureScheme::RSA_PKCS1_SHA512, &[&RSA_SHA512]),
        (SignatureScheme::ECDSA_NISTP256_SHA256, &[&P256]),
        (SignatureScheme::ECDSA_NISTP384_SHA384, &[&P384]),
    ],
};
#[derive(Debug)]
struct P256;
impl SignatureVerificationAlgorithm for P256 {
    fn public_key_alg_id(&self) -> AlgorithmIdentifier {
        alg_id::ECDSA_P256
    }
    fn signature_alg_id(&self) -> AlgorithmIdentifier {
        alg_id::ECDSA_SHA256
    }
    fn verify_signature(
        &self,
        public_key: &[u8],
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), InvalidSignature> {
        let key = VerifyingKey::from_sec1_bytes(public_key).map_err(|_| InvalidSignature)?;
        let signature = Signature::from_der(signature).map_err(|_| InvalidSignature)?;
        key.verify(message, &signature)
            .map_err(|_| InvalidSignature)
    }
}

/// ECDSA over NIST P-384 with SHA-384 and strict DER signature decoding.
/// Rustls/webpki still owns certificate path, hostname and time validation.
#[derive(Debug)]
struct P384;
impl SignatureVerificationAlgorithm for P384 {
    fn public_key_alg_id(&self) -> AlgorithmIdentifier {
        alg_id::ECDSA_P384
    }
    fn signature_alg_id(&self) -> AlgorithmIdentifier {
        alg_id::ECDSA_SHA384
    }
    fn verify_signature(
        &self,
        public_key: &[u8],
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), InvalidSignature> {
        let key =
            p384::ecdsa::VerifyingKey::from_sec1_bytes(public_key).map_err(|_| InvalidSignature)?;
        let signature =
            p384::ecdsa::Signature::from_der(signature).map_err(|_| InvalidSignature)?;
        key.verify(message, &signature)
            .map_err(|_| InvalidSignature)
    }
}

// Public-key verification only. No RSA private operation or legacy RSA key
// exchange is enabled. Webpki owns path, name, validity and algorithm matching.
fn rsa_key(bytes: &[u8]) -> Result<rsa::RsaPublicKey, InvalidSignature> {
    let key = rsa::pkcs1::RsaPublicKey::try_from(bytes).map_err(|_|InvalidSignature)?;
    if !(256..=1024).contains(&key.modulus.as_bytes().len()) || key.public_exponent.as_bytes().len() > 5 {
        return Err(InvalidSignature);
    }
    let key = rsa::RsaPublicKey::new_with_max_size(
        rsa::BigUint::from_bytes_be(key.modulus.as_bytes()),
        rsa::BigUint::from_bytes_be(key.public_exponent.as_bytes()), 8192).map_err(|_|InvalidSignature)?;
    use rsa::traits::PublicKeyParts;
    if key.n().bits() < 2048 { return Err(InvalidSignature); }
    Ok(key)
}
macro_rules! rsa_algorithm {
    ($name:ident, $algorithm:ident, $padding:ident, $hash:ty) => {
        #[derive(Debug)]
        #[allow(non_camel_case_types)]
        struct $name;
        impl SignatureVerificationAlgorithm for $name {
            fn public_key_alg_id(&self) -> AlgorithmIdentifier { alg_id::RSA_ENCRYPTION }
            fn signature_alg_id(&self) -> AlgorithmIdentifier { alg_id::$algorithm }
            fn verify_signature(&self, public_key: &[u8], message: &[u8], signature: &[u8]) -> Result<(), InvalidSignature> {
                let key = rsa_key(public_key)?;
                let signature = rsa::$padding::Signature::try_from(signature).map_err(|_|InvalidSignature)?;
                rsa::$padding::VerifyingKey::<$hash>::new(key).verify(message, &signature).map_err(|_|InvalidSignature)
            }
        }
    }
}
rsa_algorithm!(RSA_SHA256, RSA_PKCS1_SHA256, pkcs1v15, sha2::Sha256);
rsa_algorithm!(RSA_SHA384, RSA_PKCS1_SHA384, pkcs1v15, sha2::Sha384);
rsa_algorithm!(RSA_SHA512, RSA_PKCS1_SHA512, pkcs1v15, sha2::Sha512);
rsa_algorithm!(RSA_PSS256, RSA_PSS_SHA256, pss, sha2::Sha256);
rsa_algorithm!(RSA_PSS384, RSA_PSS_SHA384, pss, sha2::Sha384);
rsa_algorithm!(RSA_PSS512, RSA_PSS_SHA512, pss, sha2::Sha512);

#[cfg(test)]
mod tests {
    use super::*;
    use p384::ecdsa::{SigningKey, signature::Signer};

    #[test]
    fn rsa_openssl_vectors_validate_each_algorithm_and_reject_mutations() {
        let public = include_bytes!("../../tests/fixtures/rsa-public.der");
        let message = include_bytes!("../../tests/fixtures/rsa-message.txt");
        let cases: &[(&dyn SignatureVerificationAlgorithm, &[u8])] = &[
            (&RSA_SHA256, include_bytes!("../../tests/fixtures/rsa-pkcs1-sha256.sig")),
            (&RSA_SHA384, include_bytes!("../../tests/fixtures/rsa-pkcs1-sha384.sig")),
            (&RSA_SHA512, include_bytes!("../../tests/fixtures/rsa-pkcs1-sha512.sig")),
            (&RSA_PSS256, include_bytes!("../../tests/fixtures/rsa-pss-sha256.sig")),
            (&RSA_PSS384, include_bytes!("../../tests/fixtures/rsa-pss-sha384.sig")),
            (&RSA_PSS512, include_bytes!("../../tests/fixtures/rsa-pss-sha512.sig")),
        ];
        for (algorithm, signature) in cases {
            algorithm.verify_signature(public, message, signature).unwrap();
            assert!(algorithm.verify_signature(public, b"altered", signature).is_err());
            let mut damaged = signature.to_vec(); damaged[17] ^= 1;
            assert!(algorithm.verify_signature(public, message, &damaged).is_err());
            assert!(algorithm.verify_signature(public, message, &signature[1..]).is_err());
            assert!(algorithm.verify_signature(&public[1..], message, signature).is_err());
            for (other, other_signature) in cases {
                if other.signature_alg_id() != algorithm.signature_alg_id() {
                    assert!(algorithm.verify_signature(public, message, other_signature).is_err());
                }
            }
        }
    }

    #[test]
    fn p384_sha384_verifies_and_rejects_mutations_and_malformed_encoding() {
        // Test-only fixed key: production adds verification only, no signing RNG.
        let key = SigningKey::from_slice(&[7; 48]).unwrap();
        let public = key.verifying_key().to_encoded_point(false);
        let message = b"P-384 SHA-384 provider verification";
        let signature: p384::ecdsa::Signature = key.sign(message);
        let der = signature.to_der();
        assert!(
            P384.verify_signature(public.as_bytes(), message, der.as_bytes())
                .is_ok()
        );
        assert!(
            P384.verify_signature(public.as_bytes(), b"altered", der.as_bytes())
                .is_err()
        );
        let mut altered = der.as_bytes().to_vec();
        *altered.last_mut().unwrap() ^= 1;
        assert!(
            P384.verify_signature(public.as_bytes(), message, &altered)
                .is_err()
        );
        assert!(
            P384.verify_signature(&[0; 97], message, der.as_bytes())
                .is_err()
        );
        assert!(
            P384.verify_signature(public.as_bytes(), message, signature.to_bytes().as_slice())
                .is_err()
        );
        altered = der.as_bytes().to_vec();
        altered.push(0);
        assert!(
            P384.verify_signature(public.as_bytes(), message, &altered)
                .is_err()
        );
    }
}
