x=by
[[ -n $x ]] && {
  {
    i=0
    while (( i < 3 )); do
      (( ++i ))
      x+=a
      (
        (
          case "$x$1" in
            a*)
              outer() {
                local x=$1
                inner() {
                  local -i n=$#
                  (( n+=1 ))
                  printf '%s\0' "5:$x:$1:$#" >&2
                  echo "err:$x" >&2
                  return 3
                }
                inner a "$x"
                echo "fn:$?:$x"
              }
              outer bx
            ;;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          exit 3
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
      if (( i == 2 )); then continue; fi
    done
  } >out 2>&1
  echo "fd:$?"
  cat out
} || echo "fallback:$?"
echo "end:$?:$x"
