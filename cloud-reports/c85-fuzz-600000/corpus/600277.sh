x=by
trap 'echo "RETURN:$?:$x"' RETURN
{
  case "$x$i" in
    a*|b*)
      outer() {
        local x=$1
        inner() {
          local x=$1
          (
            set -m
            (
              i=0
              until (( i >= 2 )); do
                (( ++i ))
                (( n+=1 ))
                printf '%s ' "43:$?:$x"
                [[ $x = a* ]]
                if (( i > 1 )); then break; fi
                :
              done
              exit "$?"
            ) &
            wait -f %+
            echo "wait:$?"
          )
        }
        inner "$x" next || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer "$x" b
    ;;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
trap - RETURN
