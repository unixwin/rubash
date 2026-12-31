x=by
(
  (
    {
      if ! false; then
        case "$x" in
          [ab]*)
            x+=z
            printf '%s\0' "57:$?:$x" >&2
            :
          ;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      else
        echo "no:$x"
      fi
    } >out 2>&1
    echo "fd:$?"
    cat out
    exit "$?"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
