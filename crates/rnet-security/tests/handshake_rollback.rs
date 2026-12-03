//! Failure recovery must restore cipher key, nonce and uncommitted peer identity.
//! Regression for RUSTSEC-2026-0626; exercises the actual selected Snow resolver.
use rnet_security::Keypair;
use snow::{Builder, HandshakeState};

fn pair(pattern: &str) -> (HandshakeState, HandshakeState, Vec<u8>) {
    let client = Keypair::generate().unwrap();
    let server = Keypair::generate().unwrap();
    let params = pattern.parse().unwrap();
    let mut a = Builder::new(params)
        .local_private_key(&client.private)
        .unwrap()
        .build_initiator()
        .unwrap();
    let mut b = Builder::new(pattern.parse().unwrap())
        .local_private_key(&server.private)
        .unwrap()
        .build_responder()
        .unwrap();
    let (mut wire, mut output) = ([0; 512], [0; 512]);
    let len = a.write_message(&[], &mut wire).unwrap();
    b.read_message(&wire[..len], &mut output).unwrap();
    let len = b.write_message(&[], &mut wire).unwrap();
    a.read_message(&wire[..len], &mut output).unwrap();
    (a, b, client.public.clone())
}

fn finish(mut a: HandshakeState, mut b: HandshakeState) {
    let (mut wire, mut output) = ([0; 512], [0; 512]);
    if !b.is_handshake_finished() {
        let len = b.write_message(&[], &mut wire).unwrap();
        a.read_message(&wire[..len], &mut output).unwrap();
    }
    let mut a = a.into_transport_mode().unwrap();
    let mut b = b.into_transport_mode().unwrap();
    let len = a.write_message(b"request", &mut wire).unwrap();
    let len = b.read_message(&wire[..len], &mut output).unwrap();
    assert_eq!(&output[..len], b"request");
    let len = b.write_message(b"response", &mut wire).unwrap();
    let len = a.read_message(&wire[..len], &mut output).unwrap();
    assert_eq!(&output[..len], b"response");
}

#[test]
fn malformed_read_restores_cipher_key_nonce_and_peer_identity() {
    for pattern in [
        "Noise_XX_25519_ChaChaPoly_SHA256",
        "Noise_X1N_25519_ChaChaPoly_SHA256",
    ] {
        let (mut a, mut b, _) = pair(pattern);
        let (mut wire, mut output) = ([0; 512], [0; 512]);
        let len = a.write_message(b"payload", &mut wire).unwrap();
        let mut tampered = wire[..len].to_vec();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(b.get_remote_static().is_none());
        assert!(b.read_message(&tampered, &mut output).is_err());
        assert!(
            b.get_remote_static().is_none(),
            "failed input exposed uncommitted identity"
        );
        let size = b
            .read_message(&wire[..len], &mut output)
            .expect("valid retry failed after corrupted input");
        assert_eq!(&output[..size], b"payload");
        finish(a, b);
    }
}

#[test]
fn failed_write_does_not_reuse_keystream_for_static_key_and_payload() {
    let (mut a, mut b, public) = pair("Noise_XX_25519_ChaChaPoly_SHA256");
    let payload = b"known chosen payload with at least thirty-two bytes";
    assert!(a.write_message(payload, &mut [0; 50]).is_err());
    let (mut wire, mut output) = ([0; 512], [0; 512]);
    let len = a.write_message(payload, &mut wire).unwrap();
    let cipher_xor: Vec<_> = wire[..32]
        .iter()
        .zip(&wire[48..80])
        .map(|(a, b)| a ^ b)
        .collect();
    let plain_xor: Vec<_> = public.iter().zip(payload).map(|(a, b)| a ^ b).collect();
    assert_ne!(
        cipher_xor, plain_xor,
        "retry leaked identity XOR chosen plaintext"
    );
    let size = b
        .read_message(&wire[..len], &mut output)
        .expect("valid retry failed after short output buffer");
    assert_eq!(&output[..size], payload);
    finish(a, b);
}
