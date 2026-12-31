x=ax
for ((i=1;i<=3;i++)); do
  :
  if (( $# == 0 )); then
    trap 'echo "ERR:$?:$x" >&2' ERR
    x+=z
    printf '%s ' "77:$x" >&2
    false
    trap - ERR
  else
    echo "no:$x"
  fi
  if [[ $x = b* ]]; then break; fi
done
echo "end:$?:$x"
