#ifndef RNET_PEER_VERIFIER_HPP
#define RNET_PEER_VERIFIER_HPP

#include "rnet/keypair.hpp"
#include <functional>
#include <memory>

namespace rnet {
/// Runtime-owned server trust decision. Receives a copied handshake identity key;
/// false or an exception rejects the peer. Calls may be concurrent on I/O workers.
/// Return promptly; never wait for poll or stop/close/destruction from this callback.
using ServerVerifier = std::function<bool(const std::array<uint8_t, 32> &)>;

namespace detail {
/// Heap-stable callback root; moves transfer its owner without changing the native context pointer.
struct VerifierState {
  ServerVerifier callback; ///< User trust policy retained until native workers have joined.
  /// Rejects an empty callable instead of accidentally accepting an unverified peer.
  explicit VerifierState(ServerVerifier value) : callback(std::move(value)) {
    if (!callback) throw std::invalid_argument("server verifier is empty");
  }
  /// C ABI trampoline; malformed input or any C++ exception rejects the handshake.
  static uint32_t invoke(void *user, const uint8_t *key, size_t length) noexcept {
    if (user == nullptr || key == nullptr || length != 32) return 0;
    try {
      std::array<uint8_t, 32> copied{};
      std::copy(key, key + 32, copied.begin());
      return static_cast<VerifierState *>(user)->callback(copied) ? 1U : 0U;
    } catch (...) { return 0; } // C++ exceptions must not cross the C/Rust ABI.
  }
  /// Borrowed creation descriptor; identity bytes are copied, this callback root is retained.
  rnet_client_security_t security(const Keypair &identity) {
    rnet_client_security_t result{};
    result.struct_size = sizeof(result); result.abi_version = RNET_ABI_VERSION;
    result.local_private_key = {identity.private_key(), 32};
    result.verify_server = invoke; result.user_data = this;
    return result;
  }
};
}  // namespace detail
}  // namespace rnet
#endif
