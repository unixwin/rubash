x=ax
if (( $# == 0 )); then
  set -E
  trap 'echo "ERR:$?:$x"' ERR
  (
    (
      (( n+=1 ))
      printf '%s\0' "73:$x:$1:$#"
      (exit 1)
      exit 3
    ) &
    wait "$!"
    echo "wait:$?"
  )
  trap - ERR
else
  echo "no:$x"
fi
