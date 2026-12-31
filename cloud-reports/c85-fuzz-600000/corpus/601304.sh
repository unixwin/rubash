x=by
(
  (
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    case "$x$i" in
      a*)
        i=0
        while (( i < 2 )); do
          (( ++i ))
          ! false && {
            x+=z
            printf '%s\0' "97:$x:$1:$#"
            (exit 1)
          } || echo "fallback:$?"
          if (( i == 2 )); then continue; fi
          :
        done
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    exit 0
  ) &
  wait
  echo "wait:$?"
)
