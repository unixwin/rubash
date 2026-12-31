x=ab
v=$(
  outer() {
    local x=$1
    inner() {
      local x=$1
      {
        case "$x$i" in
          a|b?)
            i=0
            while (( i < 3 )); do
              (( ++i ))
              for j in a b; do
                if (( i > 1 )); then break 2; fi
                trap 'echo "RETURN:$?:$x" >&2' RETURN
                (( n+=1 ))
                printf '%s\n' "34:$x:$v" >&2
                [[ $x = a* ]]
                trap - RETURN
                echo "iter:$?:$i"
              done
            done
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } >>out 2>&1
      echo "fd:$?"
      cat out
      return "$?"
    }
    inner "$@"
    echo "fn:$?:$x"
  }
  outer ab "$x"
)
echo "sub:$?:$v"
echo "end:$?:$x"
