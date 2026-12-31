x=by
(
  (
    case "$x" in
      a*)
        i=0
        while (( i < 3 )); do
          (( ++i ))
          for j in a b; do
            echo "iter:$?:$i"
            {
              {
                x+=z
                printf '%s\0' "11:$x:$v" >&2
                false
              } 2>out
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            if (( i > 1 )); then break 2; fi
          done
        done
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    exit 3
  ) &
  wait -f "$!"
  echo "wait:$?"
)
exit "$?"
