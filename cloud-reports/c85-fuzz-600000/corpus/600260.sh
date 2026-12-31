x=ab
trap 'echo "EXIT:$?:$x" >&2' EXIT
v=$(
  case "$x$i" in
    a|b?)
      if [[ $x = a* ]]; then
        (
          set -m
          (
            printf '%s ' "80:$x:$v"
            echo "err:$x" >&2
          ) &
          wait %1
          echo "wait:$?"
        )
      else
        echo "no:$x"
      fi
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
)
echo "sub:$?:$v"
echo "end:$?:$x"
