#!/bin/bash
# Keeps one model service loaded and warm on top of nvidia_rs, and repairs the
# state in which it cannot load any more.
#
#   keepwarm.sh run       the loop; start it from /boot/config/go:
#                           setsid /bin/bash /boot/config/nvdriver/keepwarm.sh run >/dev/null 2>&1 &
#   keepwarm.sh status    what the loop saw last
#
# Every INTERVAL seconds it
#   - starts the service container (and the EXTRA containers) when they are not running,
#   - sends two long requests once the service is healthy after a start, because the
#     first requests after a model load are slower,
#   - sends a short request every PROBE_EVERY seconds when nobody else has used the
#     service in between: that keeps it warm and shows within minutes that it still answers,
#   - reloads the driver (stop containers, nvrs-boot.sh reload, start containers) when the
#     service restarts over and over, when GPU memory can no longer be allocated, when it is
#     up but does not answer, or when a card's voltage/clock following has ended.
#     At most MAX_REPAIRS (three) reloads an hour.
#
# For maintenance: touch /var/run/keepwarm.hold (it is gone after a restart of the server).
# Settings: keepwarm.conf next to this script, see keepwarm.conf.example.
set -u
D=$(cd "$(dirname "$0")" && pwd)
RUN=${KEEPWARM_RUN:-/var/run}
LOG=${KEEPWARM_LOG:-/var/log/keepwarm.log}
HOLD=$RUN/keepwarm.hold
STATEFILE=$RUN/keepwarm.state
PORT=8080
EXTRA=""
INTERVAL=30
PROBE_EVERY=300
PROBE_TOKENS=48
WARM_TOKENS=512
LOAD_LIMIT=1500
MAX_REPAIRS=3
ASK_TIMEOUT=180
WARM_PROMPT="Schreibe einen ausfuehrlichen, zusammenhaengenden Sachtext ueber die Geschichte oeffentlicher Bibliotheken."
PROBE_PROMPT="Antworte in einem kurzen Satz: Wie viele Tage hat eine Woche?"
[ -r "$D/keepwarm.conf" ] || { echo "no $D/keepwarm.conf"; exit 1; }
. "$D/keepwarm.conf"
: "${SERVICE:?set SERVICE in keepwarm.conf}" "${MODEL:?set MODEL in keepwarm.conf}"

log() {
    printf '%s %s\n' "$(date '+%F %T')" "$*" >> "$LOG"
    if [ "$(stat -c %s "$LOG" 2>/dev/null || echo 0)" -gt 524288 ]; then
        tail -c 262144 "$LOG" > "$LOG.tmp" && mv "$LOG.tmp" "$LOG"
    fi
}
state() { docker inspect -f '{{.State.Status}}/{{if .State.Health}}{{.State.Health.Status}}{{end}}' "$SERVICE" 2>/dev/null; }
restarts() { docker inspect -f '{{.RestartCount}}' "$SERVICE" 2>/dev/null || echo 0; }
addr() { docker port "$SERVICE" "$PORT" 2>/dev/null | head -1; }

metric() {  # metric <name>: the sum over its series as an integer, -1 when unknown
    local a
    a=$(addr)
    [ -n "$a" ] || { echo -1; return; }
    curl -s -m 10 "http://$a/metrics" |
        awk -v n="$1" 'index($0, n) == 1 { s += $NF; f = 1 } END { if (f) printf "%d\n", s; else print -1 }'
}

ask() {  # ask <max_tokens> <prompt>: 0 when the service answered
    local a body code
    a=$(addr)
    [ -n "$a" ] || return 1
    body=$(printf '{"model":"%s","messages":[{"role":"user","content":"%s"}],"max_tokens":%d,"temperature":0}' "$MODEL" "$2" "$1")
    code=$(curl -s -m "$ASK_TIMEOUT" -o /dev/null -w '%{http_code}' -H 'Content-Type: application/json' -d "$body" "http://$a/v1/chat/completions")
    [ "$code" = 200 ]
}

# Kernel messages since nvidia_rs was loaded last (nvrs-boot.sh leaves a marker).
kernel_since_load() { dmesg | tac | sed '/nvrs-boot: loading nvidia_rs/q' | tac; }
scrub_stuck() { kernel_since_load | grep -c 'bringup note 53430001 dead0002'; }
vf_ended() {
    kernel_since_load | grep -o '0000:[0-9a-f:.]*: bringup note 535600e1' | sort | uniq -c | awk '$1 >= 3' | wc -l
}

heal() {
    local recent=0 t c
    for t in $HEALS; do [ $((SECONDS - t)) -lt 3600 ] && recent=$((recent + 1)); done
    if [ "$recent" -ge "$MAX_REPAIRS" ]; then
        [ "$gave_up" = 1 ] || log "$MAX_REPAIRS reloads within an hour did not help, waiting: $1"
        gave_up=1
        return 1
    fi
    gave_up=0
    HEALS="$HEALS $SECONDS"
    log "REPAIR: $1"
    timeout 200 docker stop -t 60 "$SERVICE" >/dev/null 2>&1
    for c in $EXTRA; do timeout 60 docker stop -t 20 "$c" >/dev/null 2>&1; done
    if [ -d /sys/module/nvidia_rs ] && [ -r "$D/nvrs-boot.sh" ]; then
        /bin/bash "$D/nvrs-boot.sh" reload
        log "driver reload rc=$?: $(tail -1 /var/log/nvrs-boot.log 2>/dev/null | cut -c1-160)"
    fi
    for c in $EXTRA "$SERVICE"; do timeout 90 docker start "$c" >/dev/null 2>&1; done
    phase=loading
    last_healthy=$SECONDS
    base=$(restarts)
}

run() {
    exec 9>"$RUN/keepwarm.lock"
    flock -n 9 || { echo "keepwarm is already running"; exit 0; }
    log "keepwarm started for $SERVICE"
    phase=unknown; fails=0; cold=0; last_probe=0; last_tokens=-1; last_healthy=$SECONDS
    base=$(restarts); HEALS=""; gave_up=0; last_state=""
    while :; do
        sleep "$INTERVAL"
        if [ -e "$HOLD" ]; then
            [ "$last_state" = hold ] || log "hold file present: paused"
            last_state=hold
            continue
        fi
        st=$(state)
        [ "$st" = "$last_state" ] || log "state: ${st:-docker is not ready}"
        last_state=$st
        printf '%s phase=%s state=%s fails=%s repairs=%s\n' "$(date '+%F %T')" "$phase" "$st" "$fails" "$(echo $HEALS | wc -w)" > "$STATEFILE"
        [ -n "$st" ] || continue
        for c in $EXTRA; do
            if [ "$(docker inspect -f '{{.State.Running}}' "$c" 2>/dev/null)" = false ]; then
                timeout 90 docker start "$c" >/dev/null 2>&1
                log "started $c"
            fi
        done
        case "$st" in
        running/healthy)
            last_healthy=$SECONDS
            base=$(restarts)
            if [ "$phase" != warm ]; then
                if ask "$WARM_TOKENS" "$WARM_PROMPT" && ask "$WARM_TOKENS" "$WARM_PROMPT"; then
                    phase=warm; fails=0; cold=0; last_probe=$SECONDS
                    last_tokens=$(metric vllm:generation_tokens_total)
                    log "warm"
                else
                    cold=$((cold + 1))
                    [ "$cold" = 1 ] && log "warm-up request failed"
                    if [ "$cold" -ge 10 ]; then
                        heal "healthy, but ten warm-up requests failed"
                        cold=0
                    fi
                fi
            elif [ $((SECONDS - last_probe)) -ge "$PROBE_EVERY" ]; then
                last_probe=$SECONDS
                tokens=$(metric vllm:generation_tokens_total)
                if [ "$tokens" != -1 ] && [ "$tokens" != "$last_tokens" ]; then
                    fails=0                 # it answered somebody else in the meantime
                elif [ "$(metric vllm:num_requests_running)" -gt 0 ]; then
                    :                       # busy with a long request
                elif ask "$PROBE_TOKENS" "$PROBE_PROMPT"; then
                    fails=0
                else
                    fails=$((fails + 1))
                    log "probe failed ($fails)"
                fi
                last_tokens=$(metric vllm:generation_tokens_total)
            fi
            if [ "$fails" -ge 2 ]; then
                heal "the service is up but does not answer"
                fails=0
            elif [ "$phase" = warm ] && [ "$(vf_ended)" -gt 0 ] && [ "$(metric vllm:num_requests_running)" -le 0 ]; then
                heal "the voltage/clock following of a card has ended"
            fi
            ;;
        running/*|restarting/*)
            phase=loading
            grown=$(($(restarts) - base))
            if [ "$(scrub_stuck)" -gt 0 ]; then
                heal "GPU memory cannot be allocated (scrub channel stuck)"
            elif [ "$grown" -ge 3 ]; then
                heal "the service restarted $grown times without becoming healthy"
            elif [ $((SECONDS - last_healthy)) -ge "$LOAD_LIMIT" ]; then
                heal "not healthy for $((SECONDS - last_healthy)) s"
            fi
            ;;
        *)
            timeout 90 docker start "$SERVICE" >/dev/null 2>&1
            log "started $SERVICE (it was ${st%/})"
            phase=loading
            last_healthy=$SECONDS
            base=$(restarts)
            ;;
        esac
    done
}

case "${1:-}" in
run) run ;;
status)
    cat "$STATEFILE" 2>/dev/null || echo "keepwarm has not run yet"
    [ -e "$HOLD" ] && echo "hold file present"
    tail -5 "$LOG" 2>/dev/null
    ;;
*) echo "usage: keepwarm.sh run | status"; exit 2 ;;
esac
