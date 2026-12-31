x=ab
if [[ -n $x ]]; then
  v=$(
    for ((i=1;i<=2;i++)); do
      outer() {
        local x=$1
        inner() {
          local x=$1
          (( n+=1 ))
          printf '%s ' "56:$x:$v"
          (( n % 2 ))
          return 0
        }
        inner b
        echo "fn:$?:$x"
      }
      outer a b
      if (( i > 1 )); then continue; fi
      :
    done
  )
  echo "sub:$?:$v"
else
  echo "no:$x"
fi
