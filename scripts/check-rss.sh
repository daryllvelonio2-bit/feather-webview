#!/usr/bin/env bash
# X3 RSS budget check (PERFORMANCE §1/§1.1/§3/§4).
#
# Reads the `IDLE_MEASURE` line printed by
# `examples/headless-render/src/bin/idle-measure.rs` (settled/empty
# VmRSS sampled from /proc/self/status, engine-attributable = delta)
# and fails when either budget is blown:
#   engine_attributable_kb > RSS_ENGINE_BUDGET_KB   (default 3072 = 3 MiB, §1 static)
#   settled_rss_kb         > RSS_SETTLED_BUDGET_KB  (default 20480 = 20 MiB, §1.1 heavy)
# Missing/malformed input fails closed — a silent no-op check is not a gate.
# RSS_ENGINE_WARN_ONLY=1 downgrades only the engine-delta failure to a
# warning (per-PR shared-runner mode; settled is always hard). Nightly
# runs strict (no override) so the <=3MB claim gates the quiet protocol.
#
# Usage:  cargo run --release -p headless-render --bin idle-measure | scripts/check-rss.sh
#         scripts/check-rss.sh < idle-measure-output.txt
set -euo pipefail

engine_budget_kb="${RSS_ENGINE_BUDGET_KB:-3072}"
settled_budget_kb="${RSS_SETTLED_BUDGET_KB:-20480}"

line="$(grep -E '^IDLE_MEASURE ' || true)"
if [ -z "$line" ]; then
  echo "::error::check-rss: no IDLE_MEASURE line on stdin (harness output missing?)"
  exit 1
fi

get_kb() { # $1 = key
  echo "$line" | tr ' ' '\n' | sed -n "s/^$1=\([0-9][0-9]*\)$/\1/p" | head -n 1
}

settled_kb="$(get_kb settled_rss_kb)"
empty_kb="$(get_kb empty_rss_kb)"
engine_kb="$(get_kb engine_attributable_kb)"

if [ -z "$settled_kb" ] || [ -z "$empty_kb" ] || [ -z "$engine_kb" ]; then
  echo "::error::check-rss: malformed IDLE_MEASURE line: $line"
  exit 1
fi

fail=0
echo "check-rss: engine_attributable=${engine_kb}KB (budget ${engine_budget_kb}KB, PERFORMANCE S.1 <=3MB over empty), settled=${settled_kb}KB (budget ${settled_budget_kb}KB, S.1.1 <=20MB), empty=${empty_kb}KB"

if [ "$engine_kb" -gt "$engine_budget_kb" ]; then
  if [ "${RSS_ENGINE_WARN_ONLY:-0}" = "1" ]; then
    echo "::warning::check-rss: engine-attributable RSS ${engine_kb}KB exceeds ${engine_budget_kb}KB budget (PERFORMANCE S.1) — warn-only per-PR mode; hard gate runs nightly, X3 stays IN_PROGRESS"
  else
    echo "::error::check-rss: engine-attributable RSS ${engine_kb}KB exceeds ${engine_budget_kb}KB budget (PERFORMANCE S.1, <=3MB idle engine RSS over empty window)"
    fail=1
  fi
fi
if [ "$settled_kb" -gt "$settled_budget_kb" ]; then
  echo "::error::check-rss: settled RSS ${settled_kb}KB exceeds ${settled_budget_kb}KB budget (PERFORMANCE S.1.1 heavy-page <=20MB settled)"
  fail=1
fi

if [ "$fail" -ne 0 ]; then
  exit 1
fi
echo "check-rss: RSS within budget (X3 leg sampled; formal claim still needs quiet-machine PERFORMANCE S.3 protocol)"
