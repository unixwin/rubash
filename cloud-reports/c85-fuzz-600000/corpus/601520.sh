x=by
[[ -n $x ]] && {
  v=$(
    (
      set -m
      (
        case "$x$1" in
          a*|b*)
            i=0
            until (( i >= 2 )); do
              (( ++i ))
              for j in a b; do
                x+=z
                printf '%s\n' "25:$x:$i:$j" >&2
                false
                if (( i == 2 )); then break 2; fi
                echo "iter:$?:$i"
              done
            done
          ;;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        exit 0
      ) &
      wait -f %+
      echo "wait:$?"
    )
  )
  echo "sub:$?:$v"
} || echo "fallback:$?"
exit "$?"
