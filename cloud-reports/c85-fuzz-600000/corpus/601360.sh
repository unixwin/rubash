x=a
[[ $x = a* ]] && {
  i=0
  until (( i >= 3 )); do
    (( ++i ))
    outer() {
      local x=$1
      inner() {
        local v=$x
        (( n+=1 ))
        printf '<%s>\n' "2:$x"
        :
        return 0
      }
      inner "$x" next && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
    if (( i == 2 )); then continue; fi
    echo "iter:$?:$i"
  done
} || echo "fallback:$?"
echo "end:$?:$x"
