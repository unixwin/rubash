x=ax
for i in 1 2 3; do
  ! false && {
    case "$x$i" in
      [ab]*)
        (
          set -m
          (
            (( n+=1 ))
            printf '%s ' "92:$?:$x" >&2
            echo "err:$x" >&2
            exit 0
          ) &
          wait %1
          echo "wait:$?"
        )
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  } || echo "fallback:$?"
  if (( i > 1 )); then break; fi
  echo "iter:$?:$i"
done
exit "$?"
