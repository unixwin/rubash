x=by
trap 'echo "EXIT:$?:$x" >&2' EXIT
v=$(
  (
    (
      [[ $x = a* ]] && {
        case "$x" in
          a|b?)
            printf '%s\n' "61:$x"
            :
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } || echo "fallback:$?"
      exit "$?"
    ) &
    wait
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
