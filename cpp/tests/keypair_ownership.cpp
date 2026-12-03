#include "rnet/keypair.hpp"
#include <cassert>
#include <utility>
extern "C" {
uint32_t rnet_abi_version() { return RNET_ABI_VERSION; }
const char *rnet_last_error_message() { return "test"; }
int32_t rnet_keypair_generate(rnet_keypair_t *out) {
  std::fill(out->private_key, out->private_key + 32, 7);
  std::fill(out->public_key, out->public_key + 32, 8);
  return RNET_OK;
}
int32_t rnet_keypair_from_private(rnet_slice_t key, rnet_keypair_t *out) {
  if (key.len != 32) return RNET_E_INVALID_ARGUMENT;
  std::copy(key.ptr, key.ptr + 32, out->private_key);
  std::fill(out->public_key, out->public_key + 32, 8);
  return RNET_OK;
}
}
static void invalid(const rnet::Keypair &key) {
  bool secret = false, public_bytes = false;
  try { (void)key.private_key(); } catch (const std::logic_error &) { secret = true; }
  try { (void)key.public_key(); } catch (const std::logic_error &) { public_bytes = true; }
  assert(secret && public_bytes);
}
int main() {
  rnet::Keypair first;
  rnet::Keypair second(std::move(first));
  invalid(first);
  assert(second.private_key()[0] == 7 && second.public_key()[0] == 8);
  first = std::move(second);
  invalid(second);
  assert(first.private_key()[0] == 7);
  first = std::move(first);
  assert(first.private_key()[0] == 7);
  uint8_t zero[32] = {};
  auto restored = rnet::Keypair::from_private_key(zero);
  assert(restored.private_key()[0] == 0); // Valid scalar input; not a moved-from owner.
  restored = std::move(second);
  invalid(restored);
}
