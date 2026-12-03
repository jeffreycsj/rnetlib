#include "rnet/game.hpp"
#include <atomic>
#include <chrono>
#include <stdexcept>

static void require(bool ok, const char *message) { if (!ok) throw std::runtime_error(message); }

int main() {
  for (auto transport : {rnet::Transport::Tcp, rnet::Transport::Udp, rnet::Transport::Kcp}) {
    for (int mode = 0; mode < 3; ++mode) {
      rnet::GameServerOptions server;
      server.transport = transport;
      server.protocol.id = 73; server.protocol.min_version = server.protocol.max_version = 1;
      rnet::Keypair client;
      std::array<uint8_t, 32> expected{};
      std::copy(server.keypair.public_key(), server.keypair.public_key() + 32, expected.begin());
      std::atomic<unsigned> calls{0}, shutdown_rejected{0};
      rnet::GameRuntime *active = nullptr;
      rnet_game_config_t config{};
      rnet::check(rnet_game_config_init(&config));
      rnet_game_quality_policy_t policy{};
      rnet::check(rnet_game_quality_policy_init(&policy));
      policy.minimum_rtt_samples = 1;
      config.scheduled_max_queued_messages = 1;
      config.quality_policy = &policy; config.resume_ticket_ttl_ms = 1000; config.max_resume_tickets = 1;
      rnet::GameRuntime original(config, client, rnet::ServerVerifier([&](const std::array<uint8_t, 32> &key) {
        ++calls;
        if (key != expected) return false;
        try { active->stop(); } catch (const rnet::Error &e) { if (e.status() == RNET_E_INVALID_STATE) ++shutdown_rejected; }
        if (mode == 2) throw std::runtime_error("verifier failed");
        return mode == 0;
      }));
      // Callback context must survive a wrapper move without pointing at the old object.
      rnet::GameRuntime runtime(std::move(original)); active = &runtime;
      auto listener = runtime.listen(server);
      rnet::GameClientOptions options;
      options.transport = transport; options.protocol = server.protocol;
      options.port = runtime.local_port(listener); options.bind_host = "127.0.0.1";
      runtime.connect(options);
      rnet_session_t ready_session = 0;
      unsigned ready = 0; bool failed = false, auth = false;
      auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(5);
      while (ready != 2 && !failed && std::chrono::steady_clock::now() < deadline) {
        for (const auto &event : runtime.poll(32, 5)) {
          if (event.type == RNET_GAME_AUTH_REQUEST) { auth = true; runtime.auth_decide(event.session, true); }
          if (event.type == RNET_GAME_SESSION_READY) { ++ready; ready_session = event.session; }
          if (event.type == RNET_GAME_JOIN_FAILED) failed = true;
        }
      }
      require(calls == 1 && shutdown_rejected == 1, "callback lifecycle guard failed");
      require(mode == 0 ? ready == 2 && !failed : failed && !auth && ready == 0, "verifier trust decision failed");
      if (mode == 0) {
        runtime.send(ready_session, "a", 1);
        bool blocked = false;
        try { runtime.send(ready_session, "b", 1); }
        catch (const rnet::Error &e) { blocked = e.status() == RNET_E_WOULD_BLOCK; }
        require(blocked, "full game queue must reject before forwarding");
        require(runtime.flush_scheduled(0) == 0 && runtime.flush_scheduled(1) == 1, "explicit scheduled flush failed");
        unsigned writable = 0;
        auto writable_deadline = std::chrono::steady_clock::now() + std::chrono::seconds(3);
        while (!writable && std::chrono::steady_clock::now() < writable_deadline) {
          for (const auto &event : runtime.poll(1, 5)) {
            if (event.type == RNET_GAME_WRITABLE) {
              require(event.session == ready_session, "wrong writable session"); ++writable;
            }
          }
        }
        require(writable == 1, "game queue recovery was not observable in C++");
        runtime.send(ready_session, "b", 1);
        auto before = runtime.latency_metrics(); auto window = runtime.latency_metrics(true); auto after = runtime.latency_metrics();
        require(before.size() == 8 && window.size() == 8 && after.size() == 8, "latency layout");
        require(before[1].sample_count > 0 && after[1].sample_count >= before[1].sample_count, "latency window reset lifetime");
      }
      runtime.close();
      // The lower-level transport facade must expose the same trust callback.
      rnet_config_t network{}; rnet::check(rnet_config_init(&network));
      rnet::Runtime raw(network, client, rnet::ServerVerifier([](const std::array<uint8_t, 32> &) { return false; }));
      raw.close();
    }
  }
}
