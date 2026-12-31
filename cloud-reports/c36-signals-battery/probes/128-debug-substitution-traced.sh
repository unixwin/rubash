set -T
trap 'echo debug' DEBUG
v=$(echo out)
printf '{%s}\n' "$v"
