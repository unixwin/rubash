x=b
if [[ $x = a* ]]; then
  for i in 1 2 3; do
    for j in a b; do
      :
      trap 'echo "ERR:$?:$x" >&2' ERR
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          v=$(
            (( n+=1 ))
            printf '%s ' "67:$x" >&2
            (( n % 2 ))
          )
          echo "sub:$?:$v"
        }
        inner a "$x" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
      trap - ERR
      if [[ $x = b* ]]; then continue 2; fi
    done
  done
else
  echo "no:$x"
fi
