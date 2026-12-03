#ifndef RNET_GAME_OBSERVE_HPP
#define RNET_GAME_OBSERVE_HPP
#include "rnet/types.hpp"

namespace rnet { namespace detail {
/// Queries required count without draining, then copies the complete cumulative or interval snapshot.
inline std::vector<LatencyMetric> game_latency_metrics(rnet_runtime_t handle, bool drain_window) {
    size_t count = 0;
    check(rnet_game_latency_snapshot(handle, NULL, 0, &count,
                                   drain_window ? 1U : 0U));
    std::vector<rnet_latency_metric_t> raw(count);
    check(rnet_game_latency_snapshot(handle, raw.empty() ? NULL : raw.data(),
                                   raw.size(), &count,
                                   drain_window ? 1U : 0U));
    std::vector<LatencyMetric> result;
    result.reserve(count);
    for (size_t index = 0; index < count; ++index) {
      LatencyMetric metric;
      metric.kind = raw[index].kind;
      metric.sample_count = raw[index].sample_count;
      metric.p50_us = raw[index].p50_us;
      metric.p90_us = raw[index].p90_us;
      metric.p95_us = raw[index].p95_us;
      metric.p99_us = raw[index].p99_us;
      metric.p999_us = raw[index].p999_us;
      metric.max_us = raw[index].max_us;
      result.push_back(metric);
    }
    return result;
  }

} }
#endif
