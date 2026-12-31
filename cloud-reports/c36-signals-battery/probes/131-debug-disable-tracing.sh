set -T
g() { echo g; }
f() { set +T; g; echo f; }
trap 'printf D' DEBUG
f
echo done
