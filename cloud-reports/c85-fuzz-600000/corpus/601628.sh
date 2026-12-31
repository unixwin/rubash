x=by
v=$(
  case "$x$1" in
    [ab]*)
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        for j in a b; do
          x+=a
          ! false && {
            set -E
            trap 'echo "ERR:$?:$x"' ERR
            printf '<%s>\n' "68:$?:$x" >&2
            false
            trap - ERR
          } || echo "fallback:$?"
          if (( i == 2 )); then continue 2; fi
        done
      done
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
)
echo "sub:$?:$v"
