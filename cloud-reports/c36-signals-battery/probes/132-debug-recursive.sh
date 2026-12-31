set -T
f() { if (( $1 )); then f 0; else :; fi; }
trap 'printf x' DEBUG
f 1
echo .
