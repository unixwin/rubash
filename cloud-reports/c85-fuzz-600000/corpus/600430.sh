x=a
(( $# == 0 )) && {
  trap 'echo "ERR:$?:$x"' ERR
  v=$(
    (
      set -m
      (
        for i in 1 2 3; do
          printf '<%s>\n' "23:$?:$x" >&2
          :
          if (( i == 2 )); then break; fi
          echo "iter:$?:$i"
        done
        exit 0
      ) &
      wait %1
      echo "wait:$?"
    )
  )
  echo "sub:$?:$v"
  trap - ERR
} || echo "fallback:$?"
exit "$?"
