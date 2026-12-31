set -ET
trap ':' DEBUG
trap 'echo error' ERR
trap 'echo returned' RETURN
f() { :; }
(trap 'new' TERM; trap -p; false; f)
