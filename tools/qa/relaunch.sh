#!/bin/bash
# relaunch.sh INSTANCE VERSION WORLD: quit that instance's game and start it on VERSION.
set -e
inst=$1 ver=$2 world=$3
R=$XDG_RUNTIME_DIR/horizon-mineagent
eval "$(agentdesk env)"
if [ -S "$R/$inst.control.sock" ]; then horizon-ctl --socket "$R/$inst.control.sock" --timeout 10 quit >/dev/null 2>&1 || true; fi
for i in $(seq 1 30); do pgrep -f "instances/$inst\b" >/dev/null || pgrep -f "INST_ID=$inst" >/dev/null || break; sleep 1; done
sleep 3
cd ~
setsid nohup horizon-launcher play --instance "$inst" --version "$ver" --world "$world" --arg --control-socket --arg "$R/$inst.control.sock" </dev/null >"$HOME/.local/state/horizon-mineagent/$inst-play.log" 2>&1 &
for i in $(seq 1 90); do
  if [ -S "$R/$inst.sock" ] && python3 -c "
import json,socket,sys;s=socket.socket(socket.AF_UNIX);s.settimeout(3);s.connect('$R/$inst.sock');s.sendall(b'{\"id\":1,\"tool\":\"game.get_state\",\"arguments\":{}}\n');r=json.loads(s.makefile().readline());sys.exit(0 if r.get('result',{}).get('inWorld') else 1)" 2>/dev/null; then echo "ready after ${i}x2s"; exit 0; fi
  sleep 2
done
echo "not ready"; exit 1
