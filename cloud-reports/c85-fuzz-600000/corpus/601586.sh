x=ax
(( $# == 0 )) && {
  trap 'echo "RETURN:$?:$x"' RETURN
  i=0
  while (( i < 3 )); do
    (( ++i ))
    if (( i == 2 )); then break; fi
    outer() {
      local x=$1
      inner() {
        local x=$1
        (( n+=1 ))
        printf '<%s>\n' "83:$x:$i:$j"
        (exit 3)
        return 3
      }
      inner "$x" next
      echo "fn:$?:$x"
    }
    outer "$x" b
    :
  done
  trap - RETURN
} || echo "fallback:$?"
