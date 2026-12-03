use rnet_security::Keypair;
use snow::{
    params::DHChoice,
    resolvers::{CryptoResolver, DefaultResolver},
};

fn bytes(hex: &str) -> [u8; 32] {
    std::array::from_fn(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap())
}

// RFC 7748 section 6.1: independent expected values, not two copies of the same algorithm.
#[test]
fn identity_restore_and_noise_dh_match_rfc7748() {
    let alice_private = bytes("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
    let alice_public = bytes("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
    let bob_private = bytes("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
    let bob_public = bytes("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
    let shared = bytes("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");
    for (private, public, peer) in [
        (alice_private, alice_public, bob_public),
        (bob_private, bob_public, alice_public),
    ] {
        assert_eq!(Keypair::from_private(&private).unwrap().public, public);
        let mut dh = DefaultResolver.resolve_dh(&DHChoice::Curve25519).unwrap();
        dh.set(&private);
        assert_eq!(dh.pubkey(), public);
        let mut actual = [0; 32];
        dh.dh(&peer, &mut actual).unwrap();
        assert_eq!(actual, shared);
    }
}

#[test]
fn noise_dh_rejects_noncontributory_peers_without_returning_key_material() {
    let mut dh = DefaultResolver.resolve_dh(&DHChoice::Curve25519).unwrap();
    dh.set(&[42; 32]);
    let mut one = [0; 32];
    one[0] = 1;
    let mut prime = [0xff; 32];
    prime[0] = 0xed;
    prime[31] = 0x7f;
    let mut masked_zero = [0; 32];
    masked_zero[31] = 0x80;
    for peer in [[0; 32], one, prime, masked_zero] {
        let mut output = [0xaa; 32];
        assert!(
            dh.dh(&peer, &mut output).is_err(),
            "low-order peer accepted: {peer:?}"
        );
        assert_eq!(output, [0xaa; 32], "failed DH must not expose a shared key");
    }
}

#[test]
fn noise_dh_preserves_rfc7748_noncanonical_input_semantics() {
    let mut dh = DefaultResolver.resolve_dh(&DHChoice::Curve25519).unwrap();
    dh.set(&[0; 32]); // The scalar is clamped; this is not an all-zero shared secret.
    let mut canonical = [0; 32];
    canonical[0] = 9;
    let mut equivalent = [0xff; 32];
    equivalent[0] = 0xf6;
    equivalent[31] = 0x7f;
    let mut expected = [0; 32];
    let mut actual = [0; 32];
    dh.dh(&canonical, &mut expected).unwrap();
    dh.dh(&equivalent, &mut actual).unwrap();
    assert_eq!(actual, expected);
    assert_ne!(actual, [0; 32]);
}
