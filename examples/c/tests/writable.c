#define _POSIX_C_SOURCE 200809L
#include "rnet.h"
#include <assert.h>
#include <time.h>

static uint64_t now_ms(void) {
  struct timespec now;
  assert(clock_gettime(CLOCK_MONOTONIC, &now) == 0);
  return (uint64_t)now.tv_sec * 1000 + (uint64_t)now.tv_nsec / 1000000;
}

/* A single runtime owns both ends; staging capacity is deterministic and does
 * not depend on the OS socket buffer. Every exported token is released by C. */
static void run(uint32_t transport) {
  rnet_keypair_t key, client;
  assert(rnet_keypair_generate(&key) == RNET_OK);
  assert(rnet_keypair_generate(&client) == RNET_OK);
  rnet_client_security_t trust = {0};
  trust.struct_size = sizeof(trust); trust.abi_version = RNET_ABI_VERSION;
  trust.local_private_key = (rnet_slice_t){client.private_key, 32};
  trust.expected_server_public_key = (rnet_slice_t){key.public_key, 32};
  rnet_game_config_t config;
  assert(rnet_game_config_init(&config) == RNET_OK);
  config.scheduled_max_queued_messages = 1;
  uint64_t runtime = 0, listener = 0, connector = 0;
  assert(rnet_game_runtime_create(&config, &trust, &runtime) == RNET_OK);
  rnet_game_server_config_t server = {0};
  server.struct_size = sizeof(server); server.abi_version = RNET_ABI_VERSION;
  server.transport = transport; server.initial_encryption = 1;
  server.bind_host = (rnet_slice_t){(const uint8_t *)"127.0.0.1", 9};
  server.local_private_key = (rnet_slice_t){key.private_key, 32};
  server.protocol_id = 75; server.min_version = server.max_version = 1;
  assert(rnet_game_server_listen(runtime, &server, &listener) == RNET_OK);
  rnet_game_client_config_t connection = {0};
  connection.struct_size = sizeof(connection); connection.abi_version = RNET_ABI_VERSION;
  connection.transport = transport; connection.remote_host = server.bind_host;
  connection.protocol_id = 75; connection.min_version = connection.max_version = 1;
  assert(rnet_game_endpoint_local_port(runtime, listener, &connection.remote_port) == RNET_OK);
  assert(rnet_game_client_connect(runtime, &connection, &connector) == RNET_OK);
  unsigned ready = 0; uint64_t session = 0;
  uint64_t deadline = now_ms()+5000;
  while (ready != 2 && now_ms() < deadline) {
    rnet_game_event_t event = {0}; size_t count = 0;
    assert(rnet_game_poll_events(runtime, &event, 1, 5, &count) == RNET_OK);
    if (count != 0) {
      if (event.event_type == RNET_GAME_AUTH_REQUEST)
        assert(rnet_game_auth_decide(runtime, event.session, 1) == RNET_OK);
      if (event.event_type == RNET_GAME_SESSION_READY) { ready++; session = event.session; }
      if (event.buffer_token != 0) assert(rnet_game_buffer_release(runtime, event.buffer_token) == RNET_OK);
      if (event.aux_buffer_token != 0) assert(rnet_game_buffer_release(runtime, event.aux_buffer_token) == RNET_OK);
    }
  }
  assert(ready == 2);
  const uint8_t bytes[] = {0, 255}; const rnet_slice_t body = {bytes, sizeof(bytes)};
  assert(rnet_game_send(runtime, session, body) == RNET_OK);
  assert(rnet_game_send(runtime, session, body) == RNET_E_WOULD_BLOCK);
  size_t forwarded = 0;
  assert(rnet_game_flush_scheduled(runtime, 1, &forwarded) == RNET_OK && forwarded == 1);
  unsigned writable = 0; deadline = now_ms()+3000;
  while (!writable && now_ms() < deadline) {
    rnet_game_event_t event = {0}; size_t count = 0;
    assert(rnet_game_poll_events(runtime, &event, 1, 5, &count) == RNET_OK);
    if (count != 0) {
      if (event.event_type == RNET_GAME_WRITABLE) { assert(event.session == session); writable++; }
      if (event.buffer_token != 0) assert(rnet_game_buffer_release(runtime, event.buffer_token) == RNET_OK);
      if (event.aux_buffer_token != 0) assert(rnet_game_buffer_release(runtime, event.aux_buffer_token) == RNET_OK);
    }
  }
  assert(writable == 1);
  assert(rnet_game_send(runtime, session, body) == RNET_OK);
  assert(rnet_game_runtime_stop(runtime, 0) == RNET_OK);
  assert(rnet_game_runtime_destroy(runtime) == RNET_OK);
}
int main(void) {
  run(RNET_TRANSPORT_TCP); run(RNET_TRANSPORT_UDP); run(RNET_TRANSPORT_KCP);
  return 0;
}
