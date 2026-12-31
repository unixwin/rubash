x=ab
trap 'echo "DEBUG:$?:$x"' DEBUG
case "$x" in
  a*)
    outer() {
      local x=$1
      inner() {
        local v=$x
        for i in 1 2 3; do
          for j in a b; do
            if (( i == 2 )); then break 2; fi
            if [[ $x = a* ]]; then
              {
                (( n+=1 ))
                printf '%s ' "92:$x:$1:$#"
                [[ $x = a* ]]
              } >out 2>&1
              echo "fd:$?"
              cat out
            else
              echo "no:$x"
            fi
            echo "iter:$?:$i"
          done
        done
        return "$?"
      }
      ! inner "$@"
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
trap - DEBUG
