# Sourced by demo.tape, hidden: a throwaway home with a made-up history, so
# the recording never shows, or touches, the real one.
rm -rf /tmp/ctrlrsearch-demo
mkdir -p /tmp/ctrlrsearch-demo/code/shop
export HOME=/tmp/ctrlrsearch-demo
unset XDG_DATA_HOME CTRLRSEARCH_DB
# Recording one command creates the history; the made-up one replaces it.
print -rn -- true | ctrlrsearch start >/dev/null
sqlite3 ~/.local/share/ctrlrsearch/history.db < demo/seed.sql
# 12 lines instead of 20: the recording's terminal is small.
export CTRLRSEARCH_HEIGHT=12
cd ~/code/shop
PROMPT='%F{blue}%~%f $ '
eval "$(ctrlrsearch init zsh)"
clear
