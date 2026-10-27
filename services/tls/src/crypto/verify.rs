use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier};
use rustls::{
    SignatureScheme,
    crypto::WebPkiSupportedAlgorithms,
    pki_types::{AlgorithmIdentifier, InvalidSignature, SignatureVerificationAlgorithm, alg_id},
};
pub(super) static ALGORITHMS: WebPkiSupportedAlgorithms = WebPkiSupportedAlgorithms {
    all: &[&P256, &P384],
    mapping: &[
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

#[cfg(test)]
mod tests {
    use super::*;
    use p384::ecdsa::{SigningKey, signature::Signer};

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
