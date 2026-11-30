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
