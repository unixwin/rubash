x=a
case "$x$1" in
  a*)
    outer() {
      local x=$1
      inner() {
        local x=$1
        [[ $x = a* ]] && {
          i=0
          until (( i >= 3 )); do
            (( ++i ))
            for j in a b; do
              echo "iter:$?:$i"
              (( n+=1 ))
              printf '%s\0' "46:$x:$v" >&2
              :
              if (( i == 2 )); then break 2; fi
            done
          done
        } || echo "fallback:$?"
        return 0
      }
      ! inner "$x" next
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
