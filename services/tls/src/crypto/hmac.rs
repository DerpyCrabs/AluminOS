use alloc::boxed::Box;

use hmac::{Hmac, Mac};
use rustls::crypto;
use sha2::{Sha256, Sha384};

pub(crate) enum Algorithm { Sha256, Sha384 }

impl crypto::hmac::Hmac for Algorithm {
    fn with_key(&self, key: &[u8]) -> Box<dyn crypto::hmac::Key> {
        match self {
            Self::Sha256 => Box::new(Key(Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts arbitrary keys"))),
            Self::Sha384 => Box::new(Key(Hmac::<Sha384>::new_from_slice(key).expect("HMAC accepts arbitrary keys"))),
        }
    }
    fn hash_output_len(&self) -> usize {
        match self { Self::Sha256 => 32, Self::Sha384 => 48 }
    }
}

struct Key<M>(M);
impl<M: Mac + Clone + Send + Sync> crypto::hmac::Key for Key<M> {
    fn sign_concat(&self, first: &[u8], middle: &[&[u8]], last: &[u8]) -> crypto::hmac::Tag {
        let mut ctx = self.0.clone();
        ctx.update(first);
        for m in middle {
            ctx.update(m);
        }
        ctx.update(last);
        crypto::hmac::Tag::new(&ctx.finalize().into_bytes()[..])
    }

    fn tag_len(&self) -> usize {
        M::output_size()
    }
}
