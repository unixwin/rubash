x=ax
v=$(
  i=0
  while (( i < 2 )); do
    (( ++i ))
    if [[ $x = b* ]]; then break; fi
    trap 'echo "ERR:$?:$x" >&2' ERR
    outer() {
      local x=$1
      inner() {
        local x=$1
        (( n+=1 ))
        printf '<%s>\n' "73:$x:$v"
        echo "err:$x" >&2
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
    trap - ERR
    echo "iter:$?:$i"
  done
)
echo "sub:$?:$v"
