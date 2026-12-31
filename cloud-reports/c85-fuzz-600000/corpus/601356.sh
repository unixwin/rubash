x=ax
for ((i=1;i<=3;i++)); do
  ! false && {
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    case "$x$1" in
      a*|b*)
        (
          set -m
          (
            x+=z
            printf '%s\n' "71:$?:$x"
            echo "err:$x" >&2
            exit 3
          ) &
          wait
          echo "wait:$?"
        )
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  } || echo "fallback:$?"
  if (( i == 2 )); then break; fi
  :
done
echo "end:$?:$x"
