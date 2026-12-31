x=ax
[[ -n $x ]] && {
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    for j in a b; do
      if (( i == 2 )); then break 2; fi
      (
        set -m
        (
          printf '%s\n' "13:$x:$1:$#" >&2
          :
          exit "$?"
        ) &
        wait "$!"
        echo "wait:$?"
      )
      x+=a
    done
  done
} || echo "fallback:$?"
exit "$?"
