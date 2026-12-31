x=b
if [[ -n $x ]]; then
  v=$(
    case "$x$1" in
      [ab]*)
        (
          set -m
          (
            {
              i=0
              until (( i >= 3 )); do
                (( ++i ))
                echo "iter:$?:$i"
                printf '%s\n' "79:$x:$v"
                (exit 7)
                if (( i > 1 )); then continue; fi
              done
            } &>out
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            exit 0
          ) &
          wait %1
          echo "wait:$?"
        )
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  )
  echo "sub:$?:$v"
else
  echo "no:$x"
fi
