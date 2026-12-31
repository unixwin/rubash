x=ax
[[ -n $x ]] && {
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    for j in a b; do
      if [[ $x = b* ]]; then break 2; fi
      v=$(
        (
          set -m
          (
            x+=z
            printf '%s ' "86:$x" >&2
            (( n % 2 ))
            exit 0
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
      )
      echo "sub:$?:$v"
      echo "iter:$?:$i"
    done
  done
} || echo "fallback:$?"
