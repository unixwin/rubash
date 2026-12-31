x=b
if (( $# == 0 )); then
  set -E
  trap 'echo "ERR:$?:$x"' ERR
  for ((i=1;i<=3;i++)); do
    :
    printf '%s ' "61:$x:$i:$j"
    false
    if (( i == 2 )); then continue; fi
  done
  trap - ERR
else
  echo "no:$x"
fi
exit "$?"
