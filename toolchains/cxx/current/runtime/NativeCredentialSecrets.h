// SPDX-License-Identifier: MIT
#pragma once
#include <AK/Base64.h>
#include <AK/NonnullOwnPtr.h>
#include <AK/ScopeGuard.h>
#include <LibDatabase/Database.h>
#include <openssl/crypto.h>
#include <openssl/evp.h>
#include <unistd.h>

namespace AluminOS {

// The catalog owns secret identities and their pending/live/retired lifecycle.
// Ciphertexts authenticate their catalog identity as well as the password.
class NativeCredentialSecrets {
    AK_ALLOC_WITH_KMALLOC;
public:
    static constexpr size_t key_size = 32;
    static constexpr size_t max_password = 64 * KiB;

    static ErrorOr<NonnullOwnPtr<NativeCredentialSecrets>> create(NonnullRefPtr<Database::Database> database, ReadonlyBytes session_key)
    {
        if (session_key.size() != key_size) return Error::from_errno(EINVAL);
        auto store = adopt_own(*new NativeCredentialSecrets(move(database)));
        session_key.copy_to(store->m_key);
        TRY(store->m_db->execute_raw("CREATE TABLE IF NOT EXISTS CredentialCiphertexts (id TEXT PRIMARY KEY REFERENCES CredentialSecrets(id) ON DELETE CASCADE, envelope TEXT NOT NULL)"sv));
        store->m_write = TRY(store->m_db->prepare_statement("INSERT INTO CredentialCiphertexts(id,envelope) VALUES(?,?)"sv));
        store->m_read = TRY(store->m_db->prepare_statement("SELECT envelope FROM CredentialCiphertexts WHERE id=?"sv));
        return store;
    }
    ~NativeCredentialSecrets() { OPENSSL_cleanse(m_key.data(), m_key.size()); }
    ErrorOr<void> put(String const& id, ReadonlyBytes password)
    {
        if (password.size() > max_password) return Error::from_errno(EFBIG);
        auto envelope = TRY(ByteBuffer::create_uninitialized(overhead + password.size()));
        if (getentropy(envelope.data(), nonce_size) != 0) return Error::from_errno(errno);
        auto* ctx = EVP_CIPHER_CTX_new();
        if (!ctx) return Error::from_errno(ENOMEM);
        ScopeGuard cleanup = [&] { EVP_CIPHER_CTX_free(ctx); };
        int written {}, tail {};
        if (EVP_EncryptInit_ex(ctx, EVP_aes_256_gcm(), nullptr, m_key.data(), envelope.data()) != 1
            || EVP_EncryptUpdate(ctx, nullptr, &written, id.bytes().data(), id.bytes().size()) != 1
            || EVP_EncryptUpdate(ctx, envelope.data() + nonce_size, &written, password.data(), password.size()) != 1
            || EVP_EncryptFinal_ex(ctx, envelope.data() + nonce_size + written, &tail) != 1
            || static_cast<size_t>(written + tail) != password.size()
            || EVP_CIPHER_CTX_ctrl(ctx, EVP_CTRL_GCM_GET_TAG, tag_size, envelope.data() + nonce_size + password.size()) != 1)
            return Error::from_errno(EIO);
        auto encoded = TRY(encode_base64(envelope.bytes()));
        return m_db->try_execute_statement(m_write, {}, id, encoded);
    }
    ErrorOr<String> get(String const& id)
    {
        Optional<String> encoded;
        TRY(m_db->try_execute_statement(m_read, [&](auto row) -> ErrorOr<void> {
            encoded = m_db->result_column<String>(row, 0);
            return {};
        }, id));
        if (!encoded.has_value()) return Error::from_errno(ENOENT);
        if (encoded->bytes().size() > 4 * ((max_password + overhead + 2) / 3)) return Error::from_errno(EINVAL);
        auto envelope = TRY(decode_base64(*encoded));
        if (envelope.size() < overhead || envelope.size() > max_password + overhead) return Error::from_errno(EINVAL);
        auto length = envelope.size() - overhead;
        auto plaintext = TRY(ByteBuffer::create_uninitialized(length + EVP_MAX_BLOCK_LENGTH));
        ScopeGuard wipe = [&] { OPENSSL_cleanse(plaintext.data(), plaintext.size()); };
        auto* ctx = EVP_CIPHER_CTX_new();
        if (!ctx) return Error::from_errno(ENOMEM);
        ScopeGuard cleanup = [&] { EVP_CIPHER_CTX_free(ctx); };
        int written {}, tail {};
        if (EVP_DecryptInit_ex(ctx, EVP_aes_256_gcm(), nullptr, m_key.data(), envelope.data()) != 1
            || EVP_DecryptUpdate(ctx, nullptr, &written, id.bytes().data(), id.bytes().size()) != 1
            || EVP_DecryptUpdate(ctx, plaintext.data(), &written, envelope.data() + nonce_size, length) != 1
            || EVP_CIPHER_CTX_ctrl(ctx, EVP_CTRL_GCM_SET_TAG, tag_size, envelope.data() + nonce_size + length) != 1
            || EVP_DecryptFinal_ex(ctx, plaintext.data() + written, &tail) != 1
            || static_cast<size_t>(written + tail) != length)
            return Error::from_string_literal("Credential authentication failed");
        return String::from_utf8(StringView { plaintext.bytes().trim(length) });
    }
private:
    explicit NativeCredentialSecrets(NonnullRefPtr<Database::Database> db) : m_db(move(db)) { }
    static constexpr size_t nonce_size = 12, tag_size = 16, overhead = nonce_size + tag_size;
    NonnullRefPtr<Database::Database> m_db;
    Array<u8, key_size> m_key {};
    Database::StatementID m_write {}, m_read {};
};
}
