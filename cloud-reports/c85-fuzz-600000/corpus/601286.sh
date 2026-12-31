x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    set -T
    trap 'echo "DEBUG:$?:$x"' DEBUG
    v=$(
      {
        i=0
        while (( i < 2 )); do
          (( ++i ))
          if (( i == 2 )); then continue; fi
          (( n+=1 ))
          printf '%s\n' "82:$x:$i:$j"
          (( n % 2 ))
          x+=a
        done
      } >out 2>&1
      echo "fd:$?"
      cat out
    )
    echo "sub:$?:$v"
    trap - DEBUG
    return 3
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer "$x" b
