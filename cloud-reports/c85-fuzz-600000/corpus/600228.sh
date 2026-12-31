x=by
for ((i=1;i<=2;i++)); do
  if (( i == 2 )); then continue; fi
  trap 'echo "ERR:$?:$x" >&2' ERR
  v=$(
    (( $# == 0 )) && {
      x+=z
      printf '%s ' "6:$x" >&2
      :
    } || echo "fallback:$?"
  )
  echo "sub:$?:$v"
  trap - ERR
  echo "iter:$?:$i"
done
