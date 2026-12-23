#!/usr/bin/env bash
# Deploy fmanga on mf-asus: pull the latest commit of main, build it here, restart.
#
#   ~/fmanga/deploy.sh            stop if downloads are queued
#   ~/fmanga/deploy.sh --force    deploy anyway (the queue is lost)
#
# From the Mac, after pushing to main:
#   ssh mf@192.168.0.42 '~/fmanga/deploy.sh'
set -euo pipefail

URL=${FMANGA_URL:-http://127.0.0.1:3001}
BIN=$HOME/.local/bin/fmanga
UNIT=$HOME/.config/systemd/user/fmanga.service
export PATH="$HOME/.cargo/bin:$PATH"

say() { printf '==> %s\n' "$*"; }
die() { printf 'Error: %s\n' "$*" >&2; exit 1; }

check_queue() {
    [[ $FORCE == --force ]] && return
    systemctl --user is-active --quiet fmanga || return 0
    local busy
    busy=$(curl -fsS -m 10 "$URL/api/v1/downloads" | python3 -c '
import json, sys
print(len(json.load(sys.stdin)["queued"]))') ||
        die "cannot read the download queue. Use --force to deploy anyway."
    (( busy == 0 )) || die "$busy download(s) queued. Wait, or use --force."
}

answers() {
    for _ in {1..20}; do
        sleep 1
        curl -fsS -m 3 -o /dev/null "$URL/" 2>/dev/null && return
    done
    return 1
}

pull() {
    [[ $(uname) == Linux ]] || die "run this on mf-asus, not here"
    [[ -z $(git status --porcelain) ]] || die "~/fmanga has local changes: $(git status --short)"
    check_queue
    say "Pulling the latest commit of main"
    git fetch --quiet --depth 1 origin main
    git reset --quiet --hard FETCH_HEAD
    git log -1 --format='    %h %s'
}

build() {
    say "Building"
    cargo build --release --locked --quiet
    cp target/release/fmanga "$BIN.new"
}

install_and_restart() {
    check_queue # a download may have started during the build
    say "Restarting fmanga"
    if ! cmp -s fmanga.service "$UNIT"; then
        cp fmanga.service "$UNIT"
        systemctl --user daemon-reload
    fi
    [[ -f $BIN ]] && cp -p "$BIN" "$BIN.prev"
    # Rename into place: a running binary cannot be overwritten.
    mv -f "$BIN.new" "$BIN"
    systemctl --user restart fmanga
    if answers; then
        say "Deployed. fmanga is answering at $URL"
        return
    fi
    journalctl --user -u fmanga -n 20 --no-pager >&2
    [[ -f $BIN.prev ]] || die "fmanga did not come back"
    mv -f "$BIN.prev" "$BIN"
    systemctl --user restart fmanga
    die "fmanga did not come back, so the previous binary was restored"
}

cd "$(dirname "$(readlink -f "$0")")"
FORCE=${1:-}
[[ -z $FORCE || $FORCE == --force ]] || die "unknown option $FORCE"
# After pulling, start again so the newest version of this script does the rest.
if [[ -z ${FMANGA_PULLED:-} ]]; then
    pull
    FMANGA_PULLED=1 exec ./deploy.sh "$@"
fi
build
install_and_restart
