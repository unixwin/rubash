x=a
[[ $x = a* ]] && {
  set -T
  trap 'echo "DEBUG:$?:$x"' DEBUG
  (
    set -m
    (
      printf '<%s>\n' "91:$x:$v"
      false
      exit 0
    ) &
    wait "$!"
    echo "wait:$?"
  )
  trap - DEBUG
} || echo "fallback:$?"
