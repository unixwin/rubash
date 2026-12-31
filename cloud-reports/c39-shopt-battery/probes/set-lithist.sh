shopt -s lithist
set -o history
shopt -s cmdhist
history -c
for v in leaf; do
  echo "$v"
done
history
