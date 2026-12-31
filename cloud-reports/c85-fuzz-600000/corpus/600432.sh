x=by
(
  set -m
  (
    case "$x$1" in
      a*|b*)
        {
          i=0
          until (( i >= 3 )); do
            (( ++i ))
            if (( i == 2 )); then break; fi
            if [[ -n $x ]]; then
              (( n+=1 ))
              printf '%s\0' "26:$x:$1:$#"
              echo "err:$x" >&2
            else
              echo "no:$x"
            fi
            echo "iter:$?:$i"
          done
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    exit "$?"
  ) &
  wait -f %+
  echo "wait:$?"
)
