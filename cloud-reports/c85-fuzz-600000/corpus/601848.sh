x=by
(
  (
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    case "$x" in
      a*)
        i=0
        while (( i < 2 )); do
          (( ++i ))
          x+=z
          printf '%s\n' "64:$x"
          echo "err:$x" >&2
          if (( i > 1 )); then continue; fi
          echo "iter:$?:$i"
        done
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    exit 3
  ) &
  wait "$!"
  echo "wait:$?"
)
