use anyhow::{anyhow, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use rand::rngs::OsRng;
use rand::RngCore;

const AUTH_DOMAIN_TAG: &[u8] = b"ekip-v1-auth-proof";

pub fn generate_salt() -> [u8; 16] {
    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    salt
}

pub fn generate_challenge() -> [u8; 32] {
    let mut challenge = [0u8; 32];
    OsRng.fill_bytes(&mut challenge);
    challenge
}

/// Derives a 32-byte room pre-shared key using Argon2id (m = 19 MiB, t = 2, p = 1).
pub fn derive_room_psk(password: &str, room_salt: &[u8; 16]) -> Result<[u8; 32]> {
    let params = Params::new(19 * 1024, 2, 1, Some(32))
        .map_err(|e| anyhow!("invalid Argon2id params: {e}"))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut psk = [0u8; 32];
    argon2
        .hash_password_into(password.as_bytes(), room_salt, &mut psk)
        .map_err(|e| anyhow!("Argon2id key derivation failed: {e}"))?;
    Ok(psk)
}

/// Computes Keyed BLAKE3 challenge-response MAC bound to both EndpointIds.
pub fn compute_auth_proof(
    room_psk: &[u8; 32],
    challenge: &[u8; 32],
    host_endpoint_id: &[u8; 32],
    client_endpoint_id: &[u8; 32],
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_keyed(room_psk);
    hasher.update(AUTH_DOMAIN_TAG);
    hasher.update(challenge);
    hasher.update(host_endpoint_id);
    hasher.update(client_endpoint_id);
    *hasher.finalize().as_bytes()
}

/// Verifies `received_proof` using constant-time `blake3::Hash` equality.
pub fn verify_auth_proof(
    room_psk: &[u8; 32],
    challenge: &[u8; 32],
    host_endpoint_id: &[u8; 32],
    client_endpoint_id: &[u8; 32],
    received_proof: &[u8; 32],
) -> bool {
    let expected = compute_auth_proof(room_psk, challenge, host_endpoint_id, client_endpoint_id);
    blake3::Hash::from_bytes(expected) == blake3::Hash::from_bytes(*received_proof)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyed_blake3_challenge_response_validation() {
        let salt = generate_salt();
        let challenge = generate_challenge();
        let host_id = [0x11u8; 32];
        let client_id = [0x22u8; 32];
        let wrong_client_id = [0x33u8; 32];

        let host_psk = derive_room_psk("hunter2-ekip", &salt).unwrap();
        let client_psk = derive_room_psk("hunter2-ekip", &salt).unwrap();
        let bad_psk = derive_room_psk("wrong-pass", &salt).unwrap();

        let valid_proof = compute_auth_proof(&client_psk, &challenge, &host_id, &client_id);
        assert!(verify_auth_proof(
            &host_psk,
            &challenge,
            &host_id,
            &client_id,
            &valid_proof
        ));

        // Wrong password fails
        let bad_proof = compute_auth_proof(&bad_psk, &challenge, &host_id, &client_id);
        assert!(!verify_auth_proof(
            &host_psk,
            &challenge,
            &host_id,
            &client_id,
            &bad_proof
        ));

        // Wrong endpoint_id (reflection / MitM binding check) fails
        assert!(!verify_auth_proof(
            &host_psk,
            &challenge,
            &host_id,
            &wrong_client_id,
            &valid_proof
        ));
    }
}
