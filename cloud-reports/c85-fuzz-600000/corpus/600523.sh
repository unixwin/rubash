x=by
case "$x$i" in
  a*|b*)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        set -T
        trap 'echo "DEBUG:$?:$x"' DEBUG
        if [[ -n $x ]]; then
          (
            (
              {
                read -r v
                (( n+=1 ))
                printf '%s ' "86:$x:$i:$j"
                echo "err:$x" >&2
              } 2>&1 >out <<<"in-$x"
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
              exit "$?"
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
        else
          echo "no:$x"
        fi
        trap - DEBUG
      }
      inner b || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
