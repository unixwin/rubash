x=a
v=$(
  i=0
  until (( i >= 3 )); do
    (( ++i ))
    if [[ $x = a* ]]; then
      outer() {
        local x=$1
        inner() {
          local v=$x
          {
            (( n+=1 ))
            printf '<%s>\n' "32:$x:$i:$j" >&2
            (exit 0)
          } 2>&1 >out
          echo "fd:$?"
          cat out
          return 3
        }
        inner a "$x" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer bx
    else
      echo "no:$x"
    fi
    if (( i > 1 )); then break; fi
    x+=a
  done
)
echo "sub:$?:$v"
exit "$?"
