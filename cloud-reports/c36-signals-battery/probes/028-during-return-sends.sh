trap 'echo urgent' URG
trap 'echo returning; kill -URG $$; echo returned' RETURN
f() { return 3; }
declare -ft f
f
echo status-$?
